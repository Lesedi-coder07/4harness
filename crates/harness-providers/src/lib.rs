//! Compositional Model Gateway (`WireDialect` × `AuthStrategy` × `StreamFramer`).
//!
//! Supports straight `OPENAI_API_KEY` usage against `https://api.openai.com/v1`
//! (both `/v1/chat/completions` and `/v1/responses`), Azure OpenAI deployments,
//! and internal OpenAI-compatible enterprise gateways (LiteLLM, vLLM).

mod command_auth;

pub use command_auth::CommandTokenRefresher;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use harness_proto::{
    Message, ProviderExtra, ReasoningEffort, ReasoningItem, ReasoningSummaryPart, Role, TokenUsage,
    ToolCall, ToolDefinition,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex, RwLock};

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("missing credentials: {0}")]
    MissingCredentials(String),

    #[error("HTTP transport error: {0}")]
    Transport(#[from] reqwest::Error),

    #[error("provider API error (HTTP {status}): {message}")]
    Api { status: u16, message: String },

    #[error("malformed provider stream payload: {0}")]
    Protocol(String),

    #[error("invalid endpoint configuration: {0}")]
    Config(String),
}

/// Normalized completion request independent of cloud hosting or wire dialect.
#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    /// Left `None` by default so reasoning models (`o3`, `o4-mini`, `gpt-5`, `gpt-6`) work seamlessly.
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
    /// Optional explicit reasoning effort (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`).
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// Returns `true` for OpenAI reasoning-first model families (`o1`, `o3`, `o4`, `gpt-5+`, `codex`,
/// `computer-use`) that require `/v1/responses` for reasoning across tool turns and reject sampling
/// parameters or unencrypted stateless reasoning replay on non-reasoning models (`gpt-4.1`, `gpt-4o`).
pub fn is_openai_reasoning_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);

    if base.contains("-chat") {
        return false;
    }

    if base.starts_with("o1")
        || base.starts_with("o3")
        || base.starts_with("o4")
        || base.contains("codex")
        || base.starts_with("computer-use")
    {
        return true;
    }

    if let Some(rest) = base.strip_prefix("gpt-") {
        let major_digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(major) = major_digits.parse::<u32>() {
            return major >= 5;
        }
    }

    false
}

/// Whether `base_url` (or its absence) points at OpenAI itself rather than a compatible gateway.
pub fn is_official_openai_base_url(base_url: Option<&str>) -> bool {
    match base_url.map(str::trim).filter(|s| !s.is_empty()) {
        None => true,
        Some(url) => {
            let lower = url.to_ascii_lowercase();
            lower.contains("://api.openai.com") || lower.contains(".api.openai.com")
        }
    }
}

fn is_chat_reasoning_tools_conflict(status_code: u16, message: &str) -> bool {
    if status_code != 400 {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("reasoning_effort")
        && (lower.contains("function") || lower.contains("tool") || lower.contains("/v1/responses"))
}

/// Live streaming delta emitted by a provider during a turn.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderStreamChunk {
    ReasoningDelta(String),
    TextDelta(String),
    ToolCallStarted {
        index: usize,
        id: String,
        name: String,
    },
    ToolCallDelta {
        index: usize,
        arguments_delta: String,
    },
    Usage(TokenUsage),
}

/// Final assembled response from one model completion call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub reasoning_items: Vec<ReasoningItem>,
    pub usage: TokenUsage,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn provider_name(&self) -> &str;
    fn default_model(&self) -> &str;

    async fn stream_completion(
        &self,
        request: CompletionRequest,
        chunk_tx: mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<ProviderResponse, ProviderError>;
}

// ===========================================================================
// Axis 1: AuthStrategy (Static API Keys -> Refreshing Cloud Workload Tokens)
// ===========================================================================

#[async_trait]
pub trait AuthStrategy: Send + Sync {
    async fn apply_headers(&self, headers: &mut HeaderMap) -> Result<(), ProviderError>;

    /// Drops a cached credential the server just rejected. Returns whether a retry could
    /// succeed because the next request will fetch a new one.
    async fn invalidate(&self) -> bool {
        false
    }
}

/// For self-hosted servers that need no credentials.
pub struct NoAuth;

#[async_trait]
impl AuthStrategy for NoAuth {
    async fn apply_headers(&self, _headers: &mut HeaderMap) -> Result<(), ProviderError> {
        Ok(())
    }
}

/// Standard `Authorization: Bearer <token>` strategy (e.g. `OPENAI_API_KEY`).
pub struct BearerTokenAuth {
    token: String,
}

impl BearerTokenAuth {
    pub fn new(token: impl Into<String>) -> Result<Self, ProviderError> {
        let token = token.into().trim().to_string();
        if token.is_empty() {
            return Err(ProviderError::MissingCredentials(
                "API key is empty. Set OPENAI_API_KEY or pass --api-key.".into(),
            ));
        }
        Ok(Self { token })
    }
}

/// Interactive/deferred bearer token strategy that allows the TUI to launch before
/// an API key is configured and lets operators set or rotate the key at runtime (`/key`).
pub struct DynamicBearerAuth {
    token: std::sync::RwLock<Option<String>>,
    env_var: String,
    /// Sends the bare key in this header instead of `Authorization: Bearer`.
    header: Option<HeaderName>,
}

impl DynamicBearerAuth {
    pub fn new(initial_token: Option<String>, env_var: impl Into<String>) -> Self {
        let env_var = env_var.into();
        let resolved = initial_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var(&env_var)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
        Self {
            token: std::sync::RwLock::new(resolved),
            env_var,
            header: None,
        }
    }

    /// Sends the key in a custom header, such as Azure's `api-key`.
    pub fn with_header(mut self, name: &str) -> Result<Self, ProviderError> {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ProviderError::Config(format!("invalid auth header name `{name}`")))?;
        self.header = Some(name);
        Ok(self)
    }

    pub fn env_var(&self) -> &str {
        &self.env_var
    }

    pub fn set_token(&self, token: impl Into<String>) -> Result<(), ProviderError> {
        let clean = token.into().trim().to_string();
        if clean.is_empty() {
            return Err(ProviderError::MissingCredentials(
                "API key must not be empty".into(),
            ));
        }
        HeaderValue::from_str(&format!("Bearer {clean}")).map_err(|_| {
            ProviderError::MissingCredentials("invalid characters in API key".into())
        })?;
        *self.token.write().expect("auth lock poisoned") = Some(clean);
        Ok(())
    }

    pub fn has_token(&self) -> bool {
        if self
            .token
            .read()
            .expect("auth lock poisoned")
            .as_ref()
            .is_some_and(|t| !t.is_empty())
        {
            return true;
        }
        std::env::var(&self.env_var)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    }

    pub fn masked_token(&self) -> Option<String> {
        let guard = self.token.read().expect("auth lock poisoned");
        let val = guard
            .clone()
            .or_else(|| std::env::var(&self.env_var).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        if val.len() > 10 {
            Some(format!("{}...{}", &val[..6], &val[val.len() - 4..]))
        } else {
            Some("[configured]".into())
        }
    }
}

#[async_trait]
impl AuthStrategy for DynamicBearerAuth {
    async fn apply_headers(&self, headers: &mut HeaderMap) -> Result<(), ProviderError> {
        let token_opt = {
            let guard = self.token.read().expect("auth lock poisoned");
            guard.clone()
        }
        .or_else(|| {
            std::env::var(&self.env_var)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

        let token = token_opt.ok_or_else(|| {
            ProviderError::MissingCredentials(format!(
                "`{}` is not configured. Run `/key <key>` in the TUI, export it, or add it to ~/.config/harness/.env",
                self.env_var
            ))
        })?;

        let (name, value) = match &self.header {
            Some(name) => (name.clone(), token),
            None => (AUTHORIZATION, format!("Bearer {token}")),
        };
        let mut value = HeaderValue::from_str(&value).map_err(|_| {
            ProviderError::MissingCredentials("invalid characters in API key".into())
        })?;
        value.set_sensitive(true);
        headers.insert(name, value);
        Ok(())
    }
}

#[async_trait]
impl AuthStrategy for BearerTokenAuth {
    async fn apply_headers(&self, headers: &mut HeaderMap) -> Result<(), ProviderError> {
        let value = HeaderValue::from_str(&format!("Bearer {}", self.token)).map_err(|_| {
            ProviderError::MissingCredentials("invalid characters in API key".into())
        })?;
        headers.insert(AUTHORIZATION, value);
        Ok(())
    }
}

/// Custom header API key strategy (e.g. Azure OpenAI `api-key: <key>`).
pub struct HeaderApiKeyAuth {
    header_name: HeaderName,
    api_key: String,
}

impl HeaderApiKeyAuth {
    pub fn new(header_name: &str, api_key: impl Into<String>) -> Result<Self, ProviderError> {
        let header_name = HeaderName::from_bytes(header_name.as_bytes())
            .map_err(|_| ProviderError::MissingCredentials("invalid auth header name".into()))?;
        let api_key = api_key.into().trim().to_string();
        if api_key.is_empty() {
            return Err(ProviderError::MissingCredentials(
                "header API key is empty".into(),
            ));
        }
        Ok(Self {
            header_name,
            api_key,
        })
    }
}

#[async_trait]
impl AuthStrategy for HeaderApiKeyAuth {
    async fn apply_headers(&self, headers: &mut HeaderMap) -> Result<(), ProviderError> {
        let value = HeaderValue::from_str(&self.api_key).map_err(|_| {
            ProviderError::MissingCredentials("invalid characters in header API key".into())
        })?;
        headers.insert(self.header_name.clone(), value);
        Ok(())
    }
}

/// Refreshable OAuth2 / Entra ID / Workload Identity token strategy.
#[async_trait]
pub trait TokenRefresher: Send + Sync {
    async fn fetch_token(&self) -> Result<(String, Duration), ProviderError>;
}

pub struct RefreshingBearerAuth {
    refresher: Arc<dyn TokenRefresher>,
    cached: RwLock<Option<(String, tokio::time::Instant)>>,
}

impl RefreshingBearerAuth {
    pub fn new(refresher: Arc<dyn TokenRefresher>) -> Self {
        Self {
            refresher,
            cached: RwLock::new(None),
        }
    }
}

#[async_trait]
impl AuthStrategy for RefreshingBearerAuth {
    async fn apply_headers(&self, headers: &mut HeaderMap) -> Result<(), ProviderError> {
        {
            let guard = self.cached.read().await;
            if let Some((token, expires_at)) = guard.as_ref() {
                if tokio::time::Instant::now() + Duration::from_secs(60) < *expires_at {
                    let val = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                        ProviderError::MissingCredentials("invalid dynamic token".into())
                    })?;
                    headers.insert(AUTHORIZATION, val);
                    return Ok(());
                }
            }
        }
        let (token, ttl) = self.refresher.fetch_token().await?;
        let expires_at = tokio::time::Instant::now() + ttl;
        let val = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| ProviderError::MissingCredentials("invalid dynamic token".into()))?;
        *self.cached.write().await = Some((token, expires_at));
        headers.insert(AUTHORIZATION, val);
        Ok(())
    }

    async fn invalidate(&self) -> bool {
        self.cached.write().await.take().is_some()
    }
}

// ===========================================================================
// Axis 2: StreamFramer (W3C SSE Frame Decoder immune to TCP chunk splits)
// ===========================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    current_event: Option<String>,
    current_data_lines: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw bytes from the network and yields any completed SSE frames.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Result<Vec<SseFrame>, ProviderError> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();

        while let Some(newline_idx) = self.buffer.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.buffer.drain(..=newline_idx).collect();
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }

            let line = String::from_utf8(line_bytes).map_err(|e| {
                ProviderError::Protocol(format!("invalid UTF-8 in SSE stream: {e}"))
            })?;

            if line.is_empty() {
                if !self.current_data_lines.is_empty() {
                    let data = self.current_data_lines.join("\n");
                    self.current_data_lines.clear();
                    let event = self.current_event.take();
                    frames.push(SseFrame { event, data });
                } else {
                    self.current_event = None;
                }
                continue;
            }

            if line.starts_with(':') {
                // SSE keep-alive comment
                continue;
            }

            if let Some(rest) = line.strip_prefix("event:") {
                self.current_event = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                let payload = rest.strip_prefix(' ').unwrap_or(rest);
                self.current_data_lines.push(payload.to_string());
            }
        }

        Ok(frames)
    }

    pub fn finish(&mut self) -> Option<SseFrame> {
        if !self.current_data_lines.is_empty() {
            let data = self.current_data_lines.join("\n");
            self.current_data_lines.clear();
            return Some(SseFrame {
                event: self.current_event.take(),
                data,
            });
        }
        None
    }
}

// ===========================================================================
// Axis 3: WireDialect (OpenAI Chat Completions & OpenAI Responses API)
// ===========================================================================

pub trait WireDialect: Send + Sync {
    fn dialect_name(&self) -> &str;
    fn endpoint_url(&self, base_url: &str, api_version: Option<&str>) -> String;
    fn build_request_body(&self, req: &CompletionRequest) -> Value;
    fn new_stream_accumulator(&self) -> Box<dyn StreamAccumulator>;
}

pub trait StreamAccumulator: Send {
    /// Returns `Ok(true)` when `[DONE]` / terminal event is reached.
    fn on_sse_frame(
        &mut self,
        frame: SseFrame,
        chunk_tx: &mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<bool, ProviderError>;

    fn finalize(self: Box<Self>) -> Result<ProviderResponse, ProviderError>;
}

// ---------------------------------------------------------------------------
// Dialect A: OpenAI `/v1/chat/completions` (OpenAI Platform + Azure + LiteLLM)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct OpenAiChatDialect;

impl WireDialect for OpenAiChatDialect {
    fn dialect_name(&self) -> &str {
        "openai-chat"
    }

    fn endpoint_url(&self, base_url: &str, api_version: Option<&str>) -> String {
        let base = base_url.trim_end_matches('/');
        if let Some(ver) = api_version {
            format!("{base}/chat/completions?api-version={ver}")
        } else {
            format!("{base}/chat/completions")
        }
    }

    fn build_request_body(&self, req: &CompletionRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| match m.role {
                Role::System => json!({
                    "role": "system",
                    "content": m.content.clone().unwrap_or_default(),
                }),
                Role::User => json!({
                    "role": "user",
                    "content": m.content.clone().unwrap_or_default(),
                }),
                Role::Assistant => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("role".into(), json!("assistant"));
                    match &m.content {
                        Some(text) if !text.is_empty() => {
                            obj.insert("content".into(), json!(text));
                        }
                        _ => {
                            obj.insert("content".into(), Value::Null);
                        }
                    }
                    if !m.tool_calls.is_empty() {
                        let tcs: Vec<Value> = m
                            .tool_calls
                            .iter()
                            .map(|tc| {
                                let mut call = json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": tc.arguments,
                                    }
                                });
                                if let Some(extra) = &tc.extra {
                                    call["extra_content"] = extra.content.clone();
                                }
                                call
                            })
                            .collect();
                        obj.insert("tool_calls".into(), Value::Array(tcs));
                    }
                    Value::Object(obj)
                }
                Role::Tool => json!({
                    "role": "tool",
                    "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content.clone().unwrap_or_default(),
                }),
            })
            .collect();

        let mut body = serde_json::Map::new();
        body.insert("model".into(), json!(req.model));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("stream".into(), json!(true));
        body.insert("stream_options".into(), json!({ "include_usage": true }));

        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }

        let reasoning_active = is_openai_reasoning_model(&req.model)
            && req.reasoning_effort != Some(ReasoningEffort::None);

        if let Some(effort) = req.reasoning_effort {
            body.insert("reasoning_effort".into(), json!(effort.as_str()));
        }
        if !reasoning_active {
            if let Some(temp) = req.temperature {
                body.insert("temperature".into(), json!(temp));
            }
        }
        if let Some(max_toks) = req.max_output_tokens {
            body.insert("max_completion_tokens".into(), json!(max_toks));
        }

        Value::Object(body)
    }

    fn new_stream_accumulator(&self) -> Box<dyn StreamAccumulator> {
        Box::new(ChatCompletionsAccumulator::default())
    }
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    item_id: Option<String>,
    name: String,
    arguments: String,
    extra_content: Option<Value>,
}

#[derive(Default)]
struct ChatCompletionsAccumulator {
    text: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    /// Which entry of `tool_calls` each streamed `index` currently refers to.
    slots: BTreeMap<usize, usize>,
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: Option<ChatUsage>,
    /// Sent by gateways that fail after the HTTP 200 has gone out.
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct ChatChoice {
    #[serde(default)]
    delta: ChatDelta,
}

#[derive(Default, Deserialize)]
struct ChatDelta {
    #[serde(default)]
    content: Option<String>,
    /// Reasoning text from Ollama and current vLLM. A `Value` because other gateways
    /// use the same name for structured data.
    #[serde(default)]
    reasoning: Option<Value>,
    /// The older name for the same text. Some servers send both.
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ChatToolCallDelta>>,
}

#[derive(Deserialize)]
struct ChatToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChatFunctionDelta>,
    /// Gemini's thought signature, which must be returned with the call.
    #[serde(default)]
    extra_content: Option<Value>,
}

#[derive(Deserialize)]
struct ChatFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ChatUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
    #[serde(default)]
    completion_tokens_details: Option<CompletionTokensDetails>,
}

#[derive(Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl ChatCompletionsAccumulator {
    /// The entry a tool-call delta belongs to. Some servers give every parallel call index 0,
    /// so a new id with a new name starts a new call even at an index already in use.
    fn slot(&mut self, delta: &ChatToolCallDelta) -> usize {
        let new_id = delta.id.as_deref().filter(|id| !id.is_empty());
        let named = delta
            .function
            .as_ref()
            .and_then(|f| f.name.as_deref())
            .is_some_and(|name| !name.is_empty());
        let next = self.tool_calls.keys().last().map_or(0, |last| last + 1);
        if let Some(&slot) = self.slots.get(&delta.index) {
            let current = self.tool_calls.get(&slot).map_or("", |tc| tc.id.as_str());
            if !named || current.is_empty() || new_id.is_none_or(|id| id == current) {
                return slot;
            }
        }
        let slot = next.max(delta.index);
        self.slots.insert(delta.index, slot);
        slot
    }
}

impl StreamAccumulator for ChatCompletionsAccumulator {
    fn on_sse_frame(
        &mut self,
        frame: SseFrame,
        chunk_tx: &mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<bool, ProviderError> {
        if frame.data.trim() == "[DONE]" {
            return Ok(true);
        }

        let parsed: ChatChunk = serde_json::from_str(&frame.data).map_err(|e| {
            ProviderError::Protocol(format!(
                "failed to decode chat SSE chunk: {e} ({})",
                frame.data
            ))
        })?;

        if let Some(error) = parsed.error {
            let status = error.get("code").and_then(Value::as_u64);
            return Err(ProviderError::Api {
                status: status.and_then(|s| u16::try_from(s).ok()).unwrap_or(502),
                message: extract_api_error_message(&json!({ "error": error }).to_string()),
            });
        }

        for choice in parsed.choices {
            let reasoning = match choice.delta.reasoning {
                Some(Value::String(text)) => Some(text),
                _ => choice.delta.reasoning_content,
            };
            if let Some(reasoning) = reasoning {
                if !reasoning.is_empty() {
                    let _ = chunk_tx.send(ProviderStreamChunk::ReasoningDelta(reasoning));
                }
            }

            if let Some(content) = choice.delta.content {
                if !content.is_empty() {
                    self.text.push_str(&content);
                    let _ = chunk_tx.send(ProviderStreamChunk::TextDelta(content));
                }
            }

            for tc_delta in choice.delta.tool_calls.unwrap_or_default() {
                let index = self.slot(&tc_delta);
                let entry = self.tool_calls.entry(index).or_default();
                let mut started_now = false;

                if tc_delta.extra_content.is_some() {
                    entry.extra_content = tc_delta.extra_content;
                }

                if let Some(id) = tc_delta.id {
                    if !id.is_empty() {
                        entry.id = id;
                        started_now = true;
                    }
                }
                if let Some(fn_delta) = tc_delta.function {
                    if let Some(name) = fn_delta.name {
                        if !name.is_empty() {
                            entry.name.push_str(&name);
                            started_now = true;
                        }
                    }
                    if started_now && !entry.id.is_empty() && !entry.name.is_empty() {
                        let _ = chunk_tx.send(ProviderStreamChunk::ToolCallStarted {
                            index,
                            id: entry.id.clone(),
                            name: entry.name.clone(),
                        });
                    }
                    if let Some(args_delta) = fn_delta.arguments {
                        if !args_delta.is_empty() {
                            entry.arguments.push_str(&args_delta);
                            let _ = chunk_tx.send(ProviderStreamChunk::ToolCallDelta {
                                index,
                                arguments_delta: args_delta,
                            });
                        }
                    }
                }
            }
        }

        if let Some(u) = parsed.usage {
            let usage = TokenUsage {
                input_tokens: u.prompt_tokens,
                output_tokens: u.completion_tokens,
                cached_input_tokens: u
                    .prompt_tokens_details
                    .and_then(|d| d.cached_tokens)
                    .unwrap_or(0),
                reasoning_tokens: u
                    .completion_tokens_details
                    .and_then(|d| d.reasoning_tokens)
                    .unwrap_or(0),
                total_tokens: u.total_tokens,
            };
            self.usage = usage.clone();
            let _ = chunk_tx.send(ProviderStreamChunk::Usage(usage));
        }

        Ok(false)
    }

    fn finalize(self: Box<Self>) -> Result<ProviderResponse, ProviderError> {
        let tool_calls: Vec<ToolCall> = self
            .tool_calls
            .into_values()
            .filter(|tc| !tc.name.is_empty())
            .enumerate()
            .map(|(idx, tc)| ToolCall {
                id: if tc.id.is_empty() {
                    format!("call_{idx}")
                } else {
                    tc.id
                },
                name: tc.name,
                arguments: if tc.arguments.is_empty() {
                    "{}".to_string()
                } else {
                    tc.arguments
                },
                item_id: tc.item_id,
                // The provider that streamed this fills in its name.
                extra: tc.extra_content.map(|content| ProviderExtra {
                    origin: String::new(),
                    content,
                }),
            })
            .collect();

        let content = if self.text.is_empty() {
            None
        } else {
            Some(self.text)
        };

        Ok(ProviderResponse {
            content,
            tool_calls,
            reasoning_items: Vec::new(),
            usage: self.usage,
        })
    }
}

// ---------------------------------------------------------------------------
// Dialect B: OpenAI `/v1/responses` API (Modern Flagship OpenAI Platform API)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct OpenAiResponsesDialect;

impl WireDialect for OpenAiResponsesDialect {
    fn dialect_name(&self) -> &str {
        "openai-responses"
    }

    fn endpoint_url(&self, base_url: &str, api_version: Option<&str>) -> String {
        let base = base_url.trim_end_matches('/');
        if let Some(ver) = api_version {
            format!("{base}/responses?api-version={ver}")
        } else {
            format!("{base}/responses")
        }
    }

    fn build_request_body(&self, req: &CompletionRequest) -> Value {
        let reasoning_capable = is_openai_reasoning_model(&req.model);
        let reasoning_active =
            reasoning_capable && req.reasoning_effort != Some(ReasoningEffort::None);

        let mut instructions_parts = Vec::new();
        let mut input_items = Vec::new();

        for m in &req.messages {
            match m.role {
                Role::System => {
                    if let Some(c) = &m.content {
                        if !c.is_empty() {
                            instructions_parts.push(c.clone());
                        }
                    }
                }
                Role::User => {
                    input_items.push(json!({
                        "role": "user",
                        "content": m.content.clone().unwrap_or_default(),
                    }));
                }
                Role::Assistant => {
                    let mut replayed_reasoning = false;
                    if reasoning_active {
                        for r in &m.reasoning_items {
                            if let Some(enc) =
                                r.encrypted_content.as_deref().filter(|s| !s.is_empty())
                            {
                                let summary: Vec<Value> = r
                                    .summary
                                    .iter()
                                    .map(|part| {
                                        json!({
                                            "type": "summary_text",
                                            "text": part.text,
                                        })
                                    })
                                    .collect();
                                let mut r_obj = serde_json::Map::new();
                                r_obj.insert("type".into(), json!("reasoning"));
                                if r.id.starts_with("rs_") {
                                    r_obj.insert("id".into(), json!(r.id));
                                }
                                r_obj.insert("summary".into(), Value::Array(summary));
                                r_obj.insert("encrypted_content".into(), json!(enc));
                                input_items.push(Value::Object(r_obj));
                                replayed_reasoning = true;
                            }
                        }
                    }

                    if let Some(text) = &m.content {
                        if !text.is_empty() {
                            input_items.push(json!({
                                "role": "assistant",
                                "content": text,
                            }));
                        }
                    }
                    for tc in &m.tool_calls {
                        let mut fc_obj = serde_json::Map::new();
                        fc_obj.insert("type".into(), json!("function_call"));
                        if replayed_reasoning {
                            if let Some(fc_id) =
                                tc.item_id.as_deref().filter(|id| id.starts_with("fc_"))
                            {
                                fc_obj.insert("id".into(), json!(fc_id));
                            }
                        }
                        fc_obj.insert("call_id".into(), json!(tc.id));
                        fc_obj.insert("name".into(), json!(tc.name));
                        fc_obj.insert("arguments".into(), json!(tc.arguments));
                        input_items.push(Value::Object(fc_obj));
                    }
                }
                Role::Tool => {
                    input_items.push(json!({
                        "type": "function_call_output",
                        "call_id": m.tool_call_id.clone().unwrap_or_default(),
                        "output": m.content.clone().unwrap_or_default(),
                    }));
                }
            }
        }

        let mut body = serde_json::Map::new();
        body.insert("model".into(), json!(req.model));
        body.insert("input".into(), Value::Array(input_items));
        body.insert("store".into(), json!(false));
        body.insert("stream".into(), json!(true));

        if reasoning_active {
            body.insert("include".into(), json!(["reasoning.encrypted_content"]));
        }

        if let Some(effort) = req.reasoning_effort {
            if reasoning_capable || effort != ReasoningEffort::None {
                body.insert("reasoning".into(), json!({ "effort": effort.as_str() }));
            }
        }

        if !instructions_parts.is_empty() {
            body.insert(
                "instructions".into(),
                json!(instructions_parts.join("\n\n")),
            );
        }

        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                        "strict": false,
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }

        if !reasoning_active {
            if let Some(temp) = req.temperature {
                body.insert("temperature".into(), json!(temp));
            }
        }
        if let Some(max_toks) = req.max_output_tokens {
            body.insert("max_output_tokens".into(), json!(max_toks));
        }

        Value::Object(body)
    }

    fn new_stream_accumulator(&self) -> Box<dyn StreamAccumulator> {
        Box::new(ResponsesAccumulator::default())
    }
}

#[derive(Default)]
struct ResponsesAccumulator {
    text: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    reasoning_items: BTreeMap<usize, ReasoningItem>,
    item_id_to_index: BTreeMap<String, usize>,
    usage: TokenUsage,
}

fn parse_reasoning_item(item: &Value) -> Option<ReasoningItem> {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let encrypted_content = item
        .get("encrypted_content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let summary = item
        .get("summary")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|part| {
                    let text = part.get("text").and_then(Value::as_str)?;
                    let kind = part
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("summary_text");
                    Some(ReasoningSummaryPart {
                        kind: kind.to_string(),
                        text: text.to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if id.is_empty() && encrypted_content.is_none() && summary.is_empty() {
        return None;
    }

    Some(ReasoningItem {
        id,
        summary,
        encrypted_content,
        origin: None,
    })
}

fn extract_message_item_text(item: &Value) -> String {
    let mut out = String::new();
    if let Some(parts) = item.get("content").and_then(Value::as_array) {
        for part in parts {
            let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "output_text" | "text" | "refusal") {
                if let Some(t) = part
                    .get("text")
                    .or_else(|| part.get("refusal"))
                    .and_then(Value::as_str)
                {
                    out.push_str(t);
                }
            }
        }
    }
    out
}

impl ResponsesAccumulator {
    fn ingest_output_item(&mut self, output_index: usize, item: &Value) {
        match item.get("type").and_then(Value::as_str) {
            Some("function_call") => {
                let item_id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                if let Some(ref id) = item_id {
                    self.item_id_to_index.insert(id.clone(), output_index);
                }
                let entry = self.tool_calls.entry(output_index).or_default();
                if entry.item_id.is_none() {
                    entry.item_id = item_id;
                }
                if let Some(call_id) = item
                    .get("call_id")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    entry.id = call_id.to_string();
                }
                if let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    entry.name = name.to_string();
                }
                if entry.arguments.is_empty() {
                    if let Some(args) = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        entry.arguments = args.to_string();
                    }
                }
            }
            Some("reasoning") => {
                if let Some(parsed) = parse_reasoning_item(item) {
                    let entry =
                        self.reasoning_items
                            .entry(output_index)
                            .or_insert_with(|| ReasoningItem {
                                id: parsed.id.clone(),
                                summary: Vec::new(),
                                encrypted_content: None,
                                origin: None,
                            });
                    if !parsed.id.is_empty() {
                        entry.id = parsed.id;
                    }
                    if !parsed.summary.is_empty() {
                        entry.summary = parsed.summary;
                    }
                    if parsed.encrypted_content.is_some() {
                        entry.encrypted_content = parsed.encrypted_content;
                    }
                }
            }
            Some("message") if self.text.is_empty() => {
                let fallback_text = extract_message_item_text(item);
                if !fallback_text.is_empty() {
                    self.text = fallback_text;
                }
            }
            _ => {}
        }
    }
}

impl StreamAccumulator for ResponsesAccumulator {
    fn on_sse_frame(
        &mut self,
        frame: SseFrame,
        chunk_tx: &mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<bool, ProviderError> {
        if frame.data.trim() == "[DONE]" {
            return Ok(true);
        }

        let payload: Value = serde_json::from_str(&frame.data).map_err(|e| {
            ProviderError::Protocol(format!("failed to decode responses SSE JSON: {e}"))
        })?;

        let event_type = frame
            .event
            .as_deref()
            .or_else(|| payload.get("type").and_then(Value::as_str))
            .unwrap_or("");

        match event_type {
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        self.text.push_str(delta);
                        let _ = chunk_tx.send(ProviderStreamChunk::TextDelta(delta.to_string()));
                    }
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        let _ =
                            chunk_tx.send(ProviderStreamChunk::ReasoningDelta(delta.to_string()));
                    }
                }
            }
            "response.output_item.added" => {
                let output_index = payload
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if let Some(item) = payload.get("item") {
                    let item_type = item.get("type").and_then(Value::as_str);
                    self.ingest_output_item(output_index, item);
                    if item_type == Some("function_call") {
                        if let Some(tc) = self.tool_calls.get(&output_index) {
                            let _ = chunk_tx.send(ProviderStreamChunk::ToolCallStarted {
                                index: output_index,
                                id: tc.id.clone(),
                                name: tc.name.clone(),
                            });
                        }
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                let output_index = payload
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .map(|i| i as usize)
                    .or_else(|| {
                        payload
                            .get("item_id")
                            .and_then(Value::as_str)
                            .and_then(|id| self.item_id_to_index.get(id).copied())
                    })
                    .unwrap_or(0);

                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        let entry = self.tool_calls.entry(output_index).or_default();
                        entry.arguments.push_str(delta);
                        let _ = chunk_tx.send(ProviderStreamChunk::ToolCallDelta {
                            index: output_index,
                            arguments_delta: delta.to_string(),
                        });
                    }
                }
            }
            "response.function_call_arguments.done" => {
                let output_index = payload
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .map(|i| i as usize)
                    .or_else(|| {
                        payload
                            .get("item_id")
                            .and_then(Value::as_str)
                            .and_then(|id| self.item_id_to_index.get(id).copied())
                    })
                    .unwrap_or(0);
                let entry = self.tool_calls.entry(output_index).or_default();
                if entry.arguments.is_empty() {
                    if let Some(args) = payload.get("arguments").and_then(Value::as_str) {
                        entry.arguments = args.to_string();
                    }
                }
            }
            "response.output_item.done" => {
                let output_index = payload
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if let Some(item) = payload.get("item") {
                    self.ingest_output_item(output_index, item);
                }
            }
            "response.completed" | "response.incomplete" => {
                if let Some(outputs) = payload
                    .pointer("/response/output")
                    .and_then(Value::as_array)
                {
                    for (idx, item) in outputs.iter().enumerate() {
                        self.ingest_output_item(idx, item);
                    }
                }
                if let Some(u) = payload.pointer("/response/usage") {
                    let input_tokens = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let output_tokens = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let total_tokens = u
                        .get("total_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(input_tokens + output_tokens);
                    let cached_input_tokens = u
                        .pointer("/input_tokens_details/cached_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let reasoning_tokens = u
                        .pointer("/output_tokens_details/reasoning_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let usage = TokenUsage {
                        input_tokens,
                        output_tokens,
                        cached_input_tokens,
                        reasoning_tokens,
                        total_tokens,
                    };
                    self.usage = usage.clone();
                    let _ = chunk_tx.send(ProviderStreamChunk::Usage(usage));
                }
                return Ok(true);
            }
            "error" | "response.failed" => {
                let msg = payload
                    .pointer("/error/message")
                    .or_else(|| payload.pointer("/response/error/message"))
                    .or_else(|| payload.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown streaming error from OpenAI Responses API");
                return Err(ProviderError::Api {
                    status: 500,
                    message: msg.to_string(),
                });
            }
            _ => {}
        }

        Ok(false)
    }

    fn finalize(self: Box<Self>) -> Result<ProviderResponse, ProviderError> {
        let tool_calls: Vec<ToolCall> = self
            .tool_calls
            .into_values()
            .filter(|tc| !tc.name.is_empty())
            .enumerate()
            .map(|(idx, tc)| ToolCall {
                id: if tc.id.is_empty() {
                    format!("call_{idx}")
                } else {
                    tc.id
                },
                name: tc.name,
                arguments: if tc.arguments.is_empty() {
                    "{}".to_string()
                } else {
                    tc.arguments
                },
                item_id: tc.item_id.filter(|id| id.starts_with("fc_")),
                extra: None,
            })
            .collect();

        let reasoning_items: Vec<ReasoningItem> = self.reasoning_items.into_values().collect();

        let content = if self.text.is_empty() {
            None
        } else {
            Some(self.text)
        };

        Ok(ProviderResponse {
            content,
            tool_calls,
            reasoning_items,
            usage: self.usage,
        })
    }
}

// ===========================================================================
// Composed HTTP Streaming Provider
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpenAiDialectKind {
    OpenaiChat,
    OpenaiResponses,
}

impl OpenAiDialectKind {
    /// Selects the optimal OpenAI wire dialect when none was explicitly pinned:
    /// - Reasoning & Responses-first models (`gpt-5+`, `gpt-6+`, `o1`, `o3`, `o4`, `codex`) always
    ///   default to `/v1/responses` (`OpenaiResponses`) so function tools and reasoning work
    ///   together across tool turns without Chat Completions `reasoning_effort` HTTP 400 conflicts.
    /// - Official OpenAI platform endpoints (`api.openai.com`) default to `/v1/responses`, which is
    ///   OpenAI's recommended primary API across modern GPT and reasoning models.
    /// - Third-party OpenAI-compatible gateways (`OPENAI_BASE_URL` pointing to vLLM, Ollama,
    ///   LiteLLM, etc.) with non-reasoning model names default to `/v1/chat/completions`.
    pub fn auto_for_endpoint(model: &str, base_url: Option<&str>) -> Self {
        if is_openai_reasoning_model(model) || is_official_openai_base_url(base_url) {
            Self::OpenaiResponses
        } else {
            Self::OpenaiChat
        }
    }

    pub fn dialect(self) -> Arc<dyn WireDialect> {
        match self {
            Self::OpenaiChat => Arc::new(OpenAiChatDialect),
            Self::OpenaiResponses => Arc::new(OpenAiResponsesDialect),
        }
    }
}

/// Connection settings for private networks. The defaults suit public APIs.
#[derive(Debug, Clone, Default)]
pub struct HttpOptions {
    /// PEM bundle of private certificate authorities, trusted in addition to the public ones.
    pub ca_file: Option<PathBuf>,
    /// PEM client certificate chain and private key for mutual TLS.
    pub client_cert: Option<(PathBuf, PathBuf)>,
    /// Longest silence from the server, including the wait for the first token.
    pub read_timeout: Option<Duration>,
}

impl HttpOptions {
    fn client(&self, base_url: &str) -> Result<reqwest::Client, ProviderError> {
        let read = |path: &PathBuf| {
            std::fs::read(path)
                .map_err(|e| ProviderError::Config(format!("cannot read {}: {e}", path.display())))
        };
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(self.read_timeout.unwrap_or(Duration::from_secs(120)))
            // A redirect would resend the prompt, and any custom key header, to another host.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("harness/", env!("CARGO_PKG_VERSION")));
        if is_loopback_url(base_url) {
            builder = builder.no_proxy();
        }
        if let Some(path) = &self.ca_file {
            let invalid = || {
                ProviderError::Config(format!("no usable PEM certificates in {}", path.display()))
            };
            let certs =
                reqwest::Certificate::from_pem_bundle(&read(path)?).map_err(|_| invalid())?;
            if certs.is_empty() {
                return Err(invalid());
            }
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        if let Some((cert, key)) = &self.client_cert {
            let mut pem = read(cert)?;
            pem.push(b'\n');
            pem.extend(read(key)?);
            let identity = reqwest::Identity::from_pem(&pem).map_err(|_| {
                ProviderError::Config(format!(
                    "{} and {} are not a PEM certificate and private key",
                    cert.display(),
                    key.display()
                ))
            })?;
            builder = builder.identity(identity);
        }
        Ok(builder.build()?)
    }
}

/// Whether `url` names this machine, so traffic to it never crosses a network.
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub struct ComposedHttpProvider {
    name: String,
    base_url: String,
    api_version: Option<String>,
    default_model: String,
    client: reqwest::Client,
    auth: Arc<dyn AuthStrategy>,
    dialect: RwLock<Arc<dyn WireDialect>>,
    max_retries: usize,
}

impl ComposedHttpProvider {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        api_version: Option<String>,
        default_model: impl Into<String>,
        auth: Arc<dyn AuthStrategy>,
        dialect: Arc<dyn WireDialect>,
    ) -> Result<Self, ProviderError> {
        Self::with_http_options(
            name,
            base_url,
            api_version,
            default_model,
            auth,
            dialect,
            &HttpOptions::default(),
        )
    }

    pub fn with_http_options(
        name: impl Into<String>,
        base_url: impl Into<String>,
        api_version: Option<String>,
        default_model: impl Into<String>,
        auth: Arc<dyn AuthStrategy>,
        dialect: Arc<dyn WireDialect>,
        http: &HttpOptions,
    ) -> Result<Self, ProviderError> {
        let base_url = base_url.into();
        let client = http.client(&base_url)?;
        Ok(Self {
            name: name.into(),
            base_url,
            api_version,
            default_model: default_model.into(),
            client,
            auth,
            dialect: RwLock::new(dialect),
            max_retries: 2,
        })
    }

    /// Zero-ceremony constructor for straight OpenAI platform keys (`https://api.openai.com/v1`).
    pub fn openai_from_key(
        api_key: impl Into<String>,
        model: impl Into<String>,
        dialect_kind: OpenAiDialectKind,
        base_url_override: Option<String>,
    ) -> Result<Self, ProviderError> {
        let auth = Arc::new(BearerTokenAuth::new(api_key)?);
        let base_url = base_url_override.unwrap_or_else(|| "https://api.openai.com/v1".into());
        Self::new(
            "openai",
            base_url,
            None,
            model,
            auth,
            dialect_kind.dialect(),
        )
    }

    pub async fn set_dialect_kind(&self, dialect_kind: OpenAiDialectKind) {
        *self.dialect.write().await = dialect_kind.dialect();
    }

    /// Models to offer in a picker. OpenAI's public API is narrowed to its mainline models;
    /// other endpoints list everything they serve.
    pub async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let models = self.list_all_models().await?;
        Ok(if is_official_openai_base_url(Some(&self.base_url)) {
            mainline_openai_models(models)
        } else {
            models
        })
    }

    /// Model IDs from `GET /models` that can drive an agent turn, newest first.
    pub async fn list_all_models(&self) -> Result<Vec<String>, ProviderError> {
        let mut url = format!("{}/models", self.base_url.trim_end_matches('/'));
        if let Some(version) = &self.api_version {
            url = format!("{url}?api-version={version}");
        }
        let mut headers = HeaderMap::new();
        self.auth.apply_headers(&mut headers).await?;
        let response = self
            .client
            .get(&url)
            .headers(headers)
            .timeout(Duration::from_secs(20))
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(ProviderError::Api {
                status: status.as_u16(),
                message: extract_api_error_message(&body),
            });
        }
        parse_model_list(&body)
    }

    /// Constructor for Azure OpenAI deployments using either `api-key` or Entra ID `AuthStrategy`.
    pub fn azure_openai(
        deployment_base_url: impl Into<String>,
        api_version: impl Into<String>,
        model_label: impl Into<String>,
        auth: Arc<dyn AuthStrategy>,
    ) -> Result<Self, ProviderError> {
        Self::new(
            "azure-openai",
            deployment_base_url,
            Some(api_version.into()),
            model_label,
            auth,
            Arc::new(OpenAiChatDialect),
        )
    }

    /// Drops opaque data that another endpoint produced. It means nothing here, may be
    /// rejected, and must not be disclosed to a different provider.
    fn drop_foreign_data(&self, messages: &mut [Message]) {
        for message in messages {
            message.reasoning_items.retain(|item| {
                // Sessions recorded before endpoints existed always used OpenAI.
                item.origin.as_deref().unwrap_or("openai") == self.name
            });
            for call in &mut message.tool_calls {
                if call.extra.as_ref().is_some_and(|e| e.origin != self.name) {
                    call.extra = None;
                }
            }
        }
    }

    /// Records this endpoint as the source of a response's opaque data.
    fn label(&self, mut response: ProviderResponse) -> ProviderResponse {
        for item in &mut response.reasoning_items {
            item.origin = Some(self.name.clone());
        }
        for extra in response
            .tool_calls
            .iter_mut()
            .filter_map(|c| c.extra.as_mut())
        {
            extra.origin = self.name.clone();
        }
        response
    }
}

#[async_trait]
impl ModelProvider for ComposedHttpProvider {
    fn provider_name(&self) -> &str {
        &self.name
    }

    fn default_model(&self) -> &str {
        &self.default_model
    }

    async fn stream_completion(
        &self,
        mut request: CompletionRequest,
        chunk_tx: mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<ProviderResponse, ProviderError> {
        let mut active_dialect = self.dialect.read().await.clone();
        self.drop_foreign_data(&mut request.messages);
        let mut attempted_reauth = false;
        let mut attempted_responses_upgrade = false;
        let mut attempted_chat_effort_downgrade = false;
        let mut attempt = 0usize;

        let response = loop {
            let url = active_dialect.endpoint_url(&self.base_url, self.api_version.as_deref());
            let body = active_dialect.build_request_body(&request);

            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            self.auth.apply_headers(&mut headers).await?;

            let send_res = self
                .client
                .post(&url)
                .headers(headers)
                .json(&body)
                .send()
                .await;

            match send_res {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        if attempted_responses_upgrade
                            && active_dialect.dialect_name() == "openai-responses"
                        {
                            *self.dialect.write().await = active_dialect.clone();
                        }
                        break resp;
                    }

                    let status_code = status.as_u16();
                    if status_code == 401 && !attempted_reauth && self.auth.invalidate().await {
                        attempted_reauth = true;
                        continue;
                    }
                    if status.is_redirection() {
                        let to = resp.headers().get("location");
                        let to = to.and_then(|v| v.to_str().ok()).unwrap_or("another URL");
                        return Err(ProviderError::Api {
                            status: status_code,
                            message: format!("redirected to {to}; redirects are not followed, so set the final base URL"),
                        });
                    }
                    let retryable = matches!(status_code, 429 | 500 | 502 | 503 | 504);
                    let retry_after_ms = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(|secs| secs.min(10) * 1000);

                    let raw_err = resp.text().await.unwrap_or_default();
                    let clean_msg = extract_api_error_message(&raw_err);

                    // Self-heal if `/v1/chat/completions` was forced against a reasoning model
                    // where function tools conflict with default `reasoning_effort`.
                    if active_dialect.dialect_name() == "openai-chat"
                        && !request.tools.is_empty()
                        && is_chat_reasoning_tools_conflict(status_code, &clean_msg)
                    {
                        if !attempted_responses_upgrade {
                            attempted_responses_upgrade = true;
                            tracing::info!(
                                model = %request.model,
                                "Chat Completions rejected function tools with default reasoning_effort; upgrading request to /v1/responses"
                            );
                            active_dialect = Arc::new(OpenAiResponsesDialect);
                            continue;
                        }
                        if !attempted_chat_effort_downgrade && request.reasoning_effort.is_none() {
                            attempted_chat_effort_downgrade = true;
                            request.reasoning_effort = Some(ReasoningEffort::None);
                            continue;
                        }
                    }

                    // If an older OpenAI-compatible gateway returned 404/405/501 when we tried
                    // upgrading from Chat Completions to `/v1/responses`, fall back to Chat
                    // Completions with `reasoning_effort: "none"`.
                    if attempted_responses_upgrade
                        && active_dialect.dialect_name() == "openai-responses"
                        && matches!(status_code, 404 | 405 | 501)
                        && !attempted_chat_effort_downgrade
                        && request.reasoning_effort.is_none()
                    {
                        attempted_chat_effort_downgrade = true;
                        tracing::info!(
                            status = status_code,
                            "gateway does not expose /v1/responses; falling back to /v1/chat/completions with reasoning_effort=none"
                        );
                        active_dialect = Arc::new(OpenAiChatDialect);
                        request.reasoning_effort = Some(ReasoningEffort::None);
                        continue;
                    }

                    if retryable && attempt < self.max_retries {
                        attempt += 1;
                        let backoff = retry_after_ms.unwrap_or(250 * (1 << attempt));
                        tracing::warn!(
                            provider = %self.name,
                            status = status_code,
                            attempt,
                            backoff_ms = backoff,
                            "transient provider HTTP error; retrying"
                        );
                        tokio::time::sleep(Duration::from_millis(backoff)).await;
                        continue;
                    }

                    return Err(ProviderError::Api {
                        status: status_code,
                        message: clean_msg,
                    });
                }
                Err(err) => {
                    if attempt < self.max_retries && (err.is_connect() || err.is_timeout()) {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
                        continue;
                    }
                    return Err(ProviderError::Transport(err));
                }
            }
        };

        let mut decoder = SseDecoder::new();
        let mut accumulator = active_dialect.new_stream_accumulator();
        let mut byte_stream = response.bytes_stream();

        while let Some(next_bytes) = byte_stream.next().await {
            let chunk = next_bytes?;
            let frames = decoder.push_bytes(&chunk)?;
            for frame in frames {
                if accumulator.on_sse_frame(frame, &chunk_tx)? {
                    return Ok(self.label(accumulator.finalize()?));
                }
            }
        }

        if let Some(trailing) = decoder.finish() {
            let _ = accumulator.on_sse_frame(trailing, &chunk_tx)?;
        }

        Ok(self.label(accumulator.finalize()?))
    }
}

fn parse_model_list(body: &str) -> Result<Vec<String>, ProviderError> {
    #[derive(Deserialize)]
    struct ModelList {
        data: Vec<ModelEntry>,
    }
    #[derive(Deserialize)]
    struct ModelEntry {
        id: String,
        #[serde(default)]
        created: i64,
    }

    // The endpoint also lists embedding, speech, image and moderation models.
    const NOT_CHAT: &[&str] = &[
        "embedding",
        "tts",
        "whisper",
        "transcribe",
        "audio",
        "realtime",
        "dall-e",
        "image",
        "moderation",
        "sora",
    ];

    let mut list: ModelList = serde_json::from_str(body)
        .map_err(|err| ProviderError::Protocol(format!("invalid model list: {err}")))?;
    list.data
        .sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
    Ok(list
        .data
        .into_iter()
        .map(|model| model.id)
        .filter(|id| !NOT_CHAT.iter().any(|kind| id.contains(kind)))
        .collect())
}

/// The newest model of each current OpenAI tier, most capable first. Snapshots, older
/// generations and specialised variants can still be selected by name. Returns the list
/// unchanged if no name matches, so a new naming scheme cannot empty the picker.
fn mainline_openai_models(models: Vec<String>) -> Vec<String> {
    const TIERS: &[&str] = &["astra", "sol", "terra", "luna"];

    let version = |id: &str, tier: &str| -> Option<(u32, u32)> {
        let version = id
            .strip_prefix("gpt-")?
            .strip_suffix(tier)?
            .strip_suffix('-')?;
        let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
        Some((major.parse().ok()?, minor.parse().ok()?))
    };
    let mainline: Vec<String> = TIERS
        .iter()
        .filter_map(|tier| {
            models
                .iter()
                .filter_map(|id| Some((version(id, tier)?, id)))
                .max()
                .map(|(_, id)| id.clone())
        })
        .collect();
    if mainline.is_empty() {
        models
    } else {
        mainline
    }
}

fn extract_api_error_message(raw_body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw_body) {
        // OpenAI, Google, Ollama, AWS, and FastAPI (vLLM) shapes.
        const POINTERS: &[&str] = &[
            "/error/message",
            "/0/error/message",
            "/error",
            "/message",
            "/Message",
            "/detail",
        ];
        if let Some(msg) = POINTERS
            .iter()
            .find_map(|p| val.pointer(p).and_then(Value::as_str))
        {
            return msg.to_string();
        }
    }
    let trimmed = raw_body.trim();
    if trimmed.is_empty() {
        "empty error response from provider".to_string()
    } else {
        trimmed.chars().take(500).collect()
    }
}

// ===========================================================================
// Scripted Deterministic Provider (Hermetic Unit Tests & CI Trajectory Evals)
// ===========================================================================

pub struct ScriptedMockProvider {
    model: String,
    responses: Mutex<Vec<ProviderResponse>>,
}

impl ScriptedMockProvider {
    pub fn new(model: impl Into<String>, responses: Vec<ProviderResponse>) -> Self {
        Self {
            model: model.into(),
            responses: Mutex::new(responses),
        }
    }
}

#[async_trait]
impl ModelProvider for ScriptedMockProvider {
    fn provider_name(&self) -> &str {
        "mock"
    }

    fn default_model(&self) -> &str {
        &self.model
    }

    async fn stream_completion(
        &self,
        _request: CompletionRequest,
        chunk_tx: mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<ProviderResponse, ProviderError> {
        let mut guard = self.responses.lock().await;
        if guard.is_empty() {
            return Err(ProviderError::Protocol(
                "ScriptedMockProvider exhausted all scripted responses".into(),
            ));
        }
        let next = guard.remove(0);
        if let Some(text) = &next.content {
            let _ = chunk_tx.send(ProviderStreamChunk::TextDelta(text.clone()));
        }
        for (idx, tc) in next.tool_calls.iter().enumerate() {
            let _ = chunk_tx.send(ProviderStreamChunk::ToolCallStarted {
                index: idx,
                id: tc.id.clone(),
                name: tc.name.clone(),
            });
            let _ = chunk_tx.send(ProviderStreamChunk::ToolCallDelta {
                index: idx,
                arguments_delta: tc.arguments.clone(),
            });
        }
        let _ = chunk_tx.send(ProviderStreamChunk::Usage(next.usage.clone()));
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_list_is_newest_first_and_chat_only() {
        let body = r#"{"object":"list","data":[
            {"id":"gpt-4.1","created":1},
            {"id":"text-embedding-3-small","created":3},
            {"id":"gpt-6.2-sol","created":2}
        ]}"#;
        assert_eq!(
            super::parse_model_list(body).unwrap(),
            vec!["gpt-6.2-sol", "gpt-4.1"]
        );
    }

    #[test]
    fn openai_picker_keeps_the_newest_model_of_each_tier() {
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let listed = ids(&[
            "gpt-6-luna",
            "gpt-6.2-cyber",
            "gpt-6.3-astra",
            "gpt-6-astra",
            "gpt-6.1-sol",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-5.6-terra",
            "gpt-5.5-pro",
            "gpt-4o-mini",
            "chat-latest",
        ]);
        assert_eq!(
            super::mainline_openai_models(listed),
            ids(&[
                "gpt-6.3-astra",
                "gpt-6.2-sol",
                "gpt-6.1-terra",
                "gpt-6-luna"
            ])
        );

        let unrecognised = ids(&["o9", "gpt-7"]);
        assert_eq!(
            super::mainline_openai_models(unrecognised.clone()),
            unrecognised
        );
    }

    use super::*;
    use axum::{body::Body, extract::Request, routing::post, Router};

    #[test]
    fn sse_decoder_reassembles_arbitrary_chunk_splits() {
        let raw = b": keep-alive\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}\r\n\r\ndata: ]}\n\n";
        let mut dec = SseDecoder::new();
        let mut collected = Vec::new();
        // Feed 3 bytes at a time to stress chunk boundaries
        for piece in raw.chunks(3) {
            collected.extend(dec.push_bytes(piece).unwrap());
        }
        assert_eq!(collected.len(), 2);
        assert_eq!(
            collected[0].data,
            "{\"choices\":[{\"delta\":{\"content\":\"Hel\"}}"
        );
        assert_eq!(collected[1].data, "]}");
    }

    #[tokio::test]
    async fn openai_chat_dialect_streams_text_and_parallel_tool_calls() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|req: Request| async move {
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                assert_eq!(auth, "Bearer sk-test-unit-key");

                let sse_payload = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Checking files...\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"README.md\\\"}\"}}]}}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":18,\"total_tokens\":60,\"prompt_tokens_details\":{\"cached_tokens\":32}}}\n\n",
                    "data: [DONE]\n\n"
                );
                axum::response::Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(Body::from(sse_payload))
                    .unwrap()
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = ComposedHttpProvider::openai_from_key(
            "sk-test-unit-key",
            "gpt-4.1",
            OpenAiDialectKind::OpenaiChat,
            Some(format!("http://{addr}/v1")),
        )
        .unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_completion(
                CompletionRequest {
                    model: "gpt-4.1".into(),
                    messages: vec![Message::user("Read README")],
                    tools: vec![],
                    temperature: None,
                    max_output_tokens: None,
                    reasoning_effort: None,
                },
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.content.as_deref(), Some("Checking files..."));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_1");
        assert_eq!(resp.tool_calls[0].name, "read_file");
        assert_eq!(resp.tool_calls[0].arguments, "{\"path\":\"README.md\"}");
        assert_eq!(resp.usage.total_tokens, 60);
        assert_eq!(resp.usage.cached_input_tokens, 32);

        let mut saw_text = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, ProviderStreamChunk::TextDelta(_)) {
                saw_text = true;
            }
        }
        assert!(saw_text);
    }

    #[tokio::test]
    async fn openai_responses_dialect_streams_text_and_function_calls() {
        let app = Router::new().route(
            "/v1/responses",
            post(|| async move {
                let sse_payload = concat!(
                    "event: response.output_text.delta\n",
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Running search.\"}\n\n",
                    "event: response.output_item.added\n",
                    "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_99\",\"name\":\"grep_search\"}}\n\n",
                    "event: response.function_call_arguments.delta\n",
                    "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"delta\":\"{\\\"pattern\\\":\\\"ModelProvider\\\"}\"}\n\n",
                    "event: response.completed\n",
                    "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":100,\"output_tokens\":25,\"total_tokens\":125}}}\n\n"
                );
                axum::response::Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(Body::from(sse_payload))
                    .unwrap()
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = ComposedHttpProvider::openai_from_key(
            "sk-test-unit-key",
            "gpt-4.1",
            OpenAiDialectKind::OpenaiResponses,
            Some(format!("http://{addr}/v1")),
        )
        .unwrap();

        let (tx, _rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_completion(
                CompletionRequest {
                    model: "gpt-4.1".into(),
                    messages: vec![Message::system("Be concise"), Message::user("Search")],
                    tools: vec![],
                    temperature: None,
                    max_output_tokens: None,
                    reasoning_effort: None,
                },
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.content.as_deref(), Some("Running search."));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_99");
        assert_eq!(resp.tool_calls[0].name, "grep_search");
        assert_eq!(
            resp.tool_calls[0].arguments,
            "{\"pattern\":\"ModelProvider\"}"
        );
        assert_eq!(resp.tool_calls[0].item_id.as_deref(), Some("fc_1"));
        assert_eq!(resp.usage.total_tokens, 125);
    }

    #[test]
    fn reasoning_model_detection_and_dialect_resolution() {
        assert!(is_openai_reasoning_model("gpt-6.2-sol"));
        assert!(is_openai_reasoning_model("gpt-5"));
        assert!(is_openai_reasoning_model("gpt-5.4-mini"));
        assert!(is_openai_reasoning_model("o3"));
        assert!(is_openai_reasoning_model("o4-mini"));
        assert!(is_openai_reasoning_model("codex-mini-latest"));
        assert!(!is_openai_reasoning_model("gpt-5-chat-latest"));
        assert!(!is_openai_reasoning_model("gpt-4.1"));
        assert!(!is_openai_reasoning_model("gpt-4o"));

        // Reasoning models always resolve to /v1/responses regardless of base URL
        assert_eq!(
            OpenAiDialectKind::auto_for_endpoint("gpt-6.2-sol", None),
            OpenAiDialectKind::OpenaiResponses
        );
        assert_eq!(
            OpenAiDialectKind::auto_for_endpoint(
                "gpt-6.2-sol",
                Some("https://gateway.corp.internal/v1")
            ),
            OpenAiDialectKind::OpenaiResponses
        );
        // Official OpenAI base URL defaults to /v1/responses even for gpt-4.1
        assert_eq!(
            OpenAiDialectKind::auto_for_endpoint("gpt-4.1", None),
            OpenAiDialectKind::OpenaiResponses
        );
        // Custom non-OpenAI base URL with non-reasoning model defaults to /v1/chat/completions
        assert_eq!(
            OpenAiDialectKind::auto_for_endpoint("llama-3.3-70b", Some("http://127.0.0.1:8000/v1")),
            OpenAiDialectKind::OpenaiChat
        );
    }

    #[test]
    fn responses_dialect_preserves_encrypted_reasoning_across_stateless_tool_turns() {
        let dialect = OpenAiResponsesDialect;
        let assistant_msg = Message::assistant_with_reasoning(
            None,
            vec![ToolCall {
                id: "call_42".into(),
                name: "list_dir".into(),
                arguments: "{}".into(),
                item_id: Some("fc_abc".into()),
                extra: None,
            }],
            vec![ReasoningItem {
                id: "rs_xyz".into(),
                summary: vec![ReasoningSummaryPart {
                    kind: "summary_text".into(),
                    text: "Inspecting workspace root".into(),
                }],
                encrypted_content: Some("gAAAA_encrypted_blob".into()),
                origin: None,
            }],
        );
        let req = CompletionRequest {
            model: "gpt-6.2-sol".into(),
            messages: vec![
                Message::system("Sys"),
                Message::user("Fix ASCII art"),
                assistant_msg,
                Message::tool_result("call_42", "list_dir", "README.md"),
            ],
            tools: vec![ToolDefinition {
                name: "list_dir".into(),
                description: "List files".into(),
                parameters: json!({"type": "object", "properties": {}}),
                source: harness_proto::ToolSource::NativeRust,
            }],
            temperature: Some(0.7), // must be omitted when reasoning is active
            max_output_tokens: None,
            reasoning_effort: Some(ReasoningEffort::High),
        };

        let body = dialect.build_request_body(&req);
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(body["reasoning"], json!({ "effort": "high" }));
        assert!(body.get("temperature").is_none());
        assert_eq!(body["tools"][0]["strict"], json!(false));

        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 4);
        assert_eq!(input[1]["type"], "reasoning");
        assert_eq!(input[1]["id"], "rs_xyz");
        assert_eq!(input[1]["encrypted_content"], "gAAAA_encrypted_blob");
        assert_eq!(input[2]["type"], "function_call");
        assert_eq!(input[2]["id"], "fc_abc");
        assert_eq!(input[2]["call_id"], "call_42");
        assert_eq!(input[3]["type"], "function_call_output");

        // Switching the same history to non-reasoning `gpt-4.1` strips encrypted reasoning & fc_ ID
        let mut non_reasoning_req = req.clone();
        non_reasoning_req.model = "gpt-4.1".into();
        non_reasoning_req.reasoning_effort = None;
        let nr_body = dialect.build_request_body(&non_reasoning_req);
        assert!(nr_body.get("include").is_none());
        assert!(nr_body.get("reasoning").is_none());
        assert!(nr_body.get("temperature").is_some());
        let nr_input = nr_body["input"].as_array().unwrap();
        assert_eq!(nr_input.len(), 3);
        assert_eq!(nr_input[1]["type"], "function_call");
        assert!(nr_input[1].get("id").is_none());
    }

    #[tokio::test]
    async fn chat_dialect_auto_upgrades_to_responses_on_reasoning_effort_tool_conflict() {
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(|| async move {
                    axum::response::Response::builder()
                        .status(400)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            r#"{"error":{"message":"On this model, function tools conflict with the default 'reasoning_effort' in Chat Completions. For reasoning across tool turns, check whether /v1/responses supports your model and settings."}}"#,
                        ))
                        .unwrap()
                }),
            )
            .route(
                "/v1/responses",
                post(|| async move {
                    let sse_payload = concat!(
                        "event: response.output_item.added\n",
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
                        "event: response.output_item.done\n",
                        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"encrypted_content\":\"enc_123\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Thinking\"}]}}\n\n",
                        "event: response.output_text.delta\n",
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Fixed via Responses API!\"}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":30,\"output_tokens\":12,\"total_tokens\":42,\"output_tokens_details\":{\"reasoning_tokens\":5}}}}\n\n"
                    );
                    axum::response::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(Body::from(sse_payload))
                        .unwrap()
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        // Explicitly initialize with OpenaiChat to simulate legacy HARNESS_OPENAI_DIALECT=openai-chat
        let provider = ComposedHttpProvider::openai_from_key(
            "sk-test-unit-key",
            "gpt-6.2-sol",
            OpenAiDialectKind::OpenaiChat,
            Some(format!("http://{addr}/v1")),
        )
        .unwrap();

        let (tx, _rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_completion(
                CompletionRequest {
                    model: "gpt-6.2-sol".into(),
                    messages: vec![Message::user("The ASCII art here is soo bad please fix!")],
                    tools: vec![ToolDefinition {
                        name: "read_file".into(),
                        description: "Read file".into(),
                        parameters: json!({"type": "object", "properties": {}}),
                        source: harness_proto::ToolSource::NativeRust,
                    }],
                    temperature: None,
                    max_output_tokens: None,
                    reasoning_effort: None,
                },
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.content.as_deref(), Some("Fixed via Responses API!"));
        assert_eq!(resp.reasoning_items.len(), 1);
        assert_eq!(resp.reasoning_items[0].id, "rs_1");
        assert_eq!(
            resp.reasoning_items[0].encrypted_content.as_deref(),
            Some("enc_123")
        );
        assert_eq!(resp.usage.reasoning_tokens, 5);
    }

    fn chat_frames(frames: &[&str]) -> Result<ProviderResponse, ProviderError> {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut acc = Box::new(ChatCompletionsAccumulator::default());
        for data in frames {
            let frame = SseFrame {
                event: None,
                data: (*data).into(),
            };
            acc.on_sse_frame(frame, &tx)?;
        }
        acc.finalize()
    }

    #[test]
    fn chat_dialect_reads_both_reasoning_field_names_once() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut acc = ChatCompletionsAccumulator::default();
        for delta in [
            r#"{"reasoning":"a"}"#,
            r#"{"reasoning_content":"b"}"#,
            r#"{"reasoning":"c","reasoning_content":"c","tool_calls":null}"#,
        ] {
            let data = format!(r#"{{"choices":[{{"delta":{delta}}}]}}"#);
            acc.on_sse_frame(SseFrame { event: None, data }, &tx)
                .unwrap();
        }
        drop(tx);
        let mut seen = String::new();
        while let Ok(ProviderStreamChunk::ReasoningDelta(text)) = rx.try_recv() {
            seen.push_str(&text);
        }
        assert_eq!(seen, "abc");
    }

    #[test]
    fn parallel_calls_sharing_an_index_stay_separate() {
        let resp = chat_frames(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read_file","arguments":"{\"p\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"arguments":"1}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"b","function":{"name":"list_dir","arguments":"{\"p\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"2}"}}]}}]}"#,
        ])
        .unwrap();
        let calls: Vec<_> = resp
            .tool_calls
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str(), c.arguments.as_str()))
            .collect();
        assert_eq!(
            calls,
            [
                ("a", "read_file", r#"{"p":1}"#),
                ("b", "list_dir", r#"{"p":2}"#)
            ]
        );
    }

    #[test]
    fn mid_stream_errors_are_not_mistaken_for_an_empty_reply() {
        let err = chat_frames(&[r#"{"error":{"message":"out of memory","code":500}}"#])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("500") && err.contains("out of memory"),
            "{err}"
        );
    }

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}/v1")
    }

    fn named(name: &str, base_url: &str, auth: Arc<dyn AuthStrategy>) -> ComposedHttpProvider {
        let dialect = OpenAiDialectKind::OpenaiChat.dialect();
        ComposedHttpProvider::new(name, base_url, None, "m", auth, dialect).unwrap()
    }

    async fn ask(
        provider: &ComposedHttpProvider,
        messages: Vec<Message>,
    ) -> Result<ProviderResponse, ProviderError> {
        let request = CompletionRequest {
            model: "m".into(),
            messages,
            tools: vec![],
            temperature: None,
            max_output_tokens: None,
            reasoning_effort: None,
        };
        provider
            .stream_completion(request, mpsc::unbounded_channel().0)
            .await
    }

    #[tokio::test]
    async fn signatures_return_only_to_the_endpoint_that_made_them() {
        const SIGNED: &str = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","extra_content":{"google":{"thought_signature":"sig"}},"function":{"name":"list_dir","arguments":"{}"}}]}}]}"#;
        let bodies = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let seen = bodies.clone();
        let base = serve(Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(body): axum::Json<Value>| {
                seen.lock().unwrap().push(body);
                async { format!("{SIGNED}\n\ndata: [DONE]\n\n") }
            }),
        ))
        .await;

        let vertex = named("vertex", &base, Arc::new(NoAuth));
        let reply = ask(&vertex, vec![Message::user("hi")]).await.unwrap();
        assert_eq!(reply.tool_calls[0].extra.as_ref().unwrap().origin, "vertex");

        let history = vec![Message::assistant(None, reply.tool_calls)];
        ask(&vertex, history.clone()).await.unwrap();
        ask(&named("other", &base, Arc::new(NoAuth)), history)
            .await
            .unwrap();

        let bodies = bodies.lock().unwrap();
        let signature = "/messages/0/tool_calls/0/extra_content/google/thought_signature";
        assert_eq!(bodies[1].pointer(signature), Some(&json!("sig")));
        assert!(!bodies[2].to_string().contains("sig"), "{}", bodies[2]);
    }

    #[test]
    fn encrypted_reasoning_is_dropped_for_other_endpoints() {
        let item = |origin: Option<&str>| ReasoningItem {
            id: "rs_1".into(),
            summary: vec![],
            encrypted_content: Some("enc".into()),
            origin: origin.map(Into::into),
        };
        let kept = |endpoint: &str| {
            let items = vec![item(None), item(Some("openai")), item(Some("azure"))];
            let mut messages = [Message::assistant_with_reasoning(None, vec![], items)];
            named(endpoint, "http://localhost/v1", Arc::new(NoAuth))
                .drop_foreign_data(&mut messages);
            messages[0].reasoning_items.len()
        };
        // Items without an origin predate named endpoints, so they came from OpenAI.
        assert_eq!((kept("openai"), kept("azure"), kept("corp")), (2, 1, 0));
    }

    #[tokio::test]
    async fn rejected_tokens_are_fetched_again_once() {
        struct Counter(std::sync::atomic::AtomicUsize);
        #[async_trait]
        impl TokenRefresher for Counter {
            async fn fetch_token(&self) -> Result<(String, Duration), ProviderError> {
                let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok((format!("t{n}"), Duration::from_secs(3600)))
            }
        }
        let base = serve(Router::new().route(
            "/v1/chat/completions",
            post(|req: Request| async move {
                if req.headers()["authorization"] == "Bearer t1" {
                    (axum::http::StatusCode::OK, "data: [DONE]\n\n")
                } else {
                    (axum::http::StatusCode::UNAUTHORIZED, "expired")
                }
            }),
        ))
        .await;
        let auth = Arc::new(RefreshingBearerAuth::new(Arc::new(Counter(0.into()))));
        ask(&named("corp", &base, auth.clone()), vec![])
            .await
            .unwrap();

        // A server that rejects every token gets one retry, not a loop.
        auth.invalidate().await;
        let err = ask(&named("corp", &base, auth), vec![]).await.unwrap_err();
        assert!(
            matches!(err, ProviderError::Api { status: 401, .. }),
            "{err}"
        );
    }

    #[tokio::test]
    async fn redirects_never_carry_the_key_elsewhere() {
        let base = serve(Router::new().route(
            "/v1/chat/completions",
            post(|req: Request| async move {
                assert_eq!(req.headers()["api-key"], "k");
                assert!(!req.headers().contains_key("authorization"));
                axum::response::Redirect::temporary("https://elsewhere.example/v1")
            }),
        ))
        .await;
        let auth = DynamicBearerAuth::new(Some("k".into()), "HARNESS_TEST_UNSET")
            .with_header("api-key")
            .unwrap();
        let err = ask(&named("azure", &base, Arc::new(auth)), vec![])
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("redirected to https://elsewhere.example"),
            "{err}"
        );
    }

    #[test]
    fn loopback_urls_are_recognized() {
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1/v1",
            "http://[::1]:8000/v1",
        ] {
            assert!(is_loopback_url(url), "{url}");
        }
        for url in ["http://localhost.corp/v1", "http://10.0.0.5/v1", "nonsense"] {
            assert!(!is_loopback_url(url), "{url}");
        }
    }
}
