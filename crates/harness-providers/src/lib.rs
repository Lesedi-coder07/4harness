//! Compositional Model Gateway (`WireDialect` × `AuthStrategy` × `StreamFramer`).
//!
//! Supports straight `OPENAI_API_KEY` usage against `https://api.openai.com/v1`
//! (both `/v1/chat/completions` and `/v1/responses`), Azure OpenAI deployments,
//! and internal OpenAI-compatible enterprise gateways (LiteLLM, vLLM).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use harness_proto::{Message, Role, TokenUsage, ToolCall, ToolDefinition};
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
}

/// Normalized completion request independent of cloud hosting or wire dialect.
#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    /// Left `None` by default so reasoning models (`o3`, `o4-mini`, `gpt-5`) work seamlessly.
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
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
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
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

    pub fn from_env(var_name: &str) -> Result<Self, ProviderError> {
        let val = std::env::var(var_name).map_err(|_| {
            ProviderError::MissingCredentials(format!(
                "environment variable `{var_name}` is not set. Get an OpenAI key at https://platform.openai.com/api-keys and export {var_name}=sk-..."
            ))
        })?;
        Self::new(val)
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
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": tc.arguments,
                                    }
                                })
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

        if let Some(temp) = req.temperature {
            body.insert("temperature".into(), json!(temp));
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
    name: String,
    arguments: String,
}

#[derive(Default)]
struct ChatCompletionsAccumulator {
    text: String,
    tool_calls: BTreeMap<usize, PartialToolCall>,
    usage: TokenUsage,
}

#[derive(Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: Option<ChatUsage>,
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
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ChatToolCallDelta>,
}

#[derive(Deserialize)]
struct ChatToolCallDelta {
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChatFunctionDelta>,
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
    cached_tokens: u64,
}

#[derive(Deserialize)]
struct CompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: u64,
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

        for choice in parsed.choices {
            if let Some(reasoning) = choice.delta.reasoning_content {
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

            for tc_delta in choice.delta.tool_calls {
                let entry = self.tool_calls.entry(tc_delta.index).or_default();
                let mut started_now = false;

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
                            index: tc_delta.index,
                            id: entry.id.clone(),
                            name: entry.name.clone(),
                        });
                    }
                    if let Some(args_delta) = fn_delta.arguments {
                        if !args_delta.is_empty() {
                            entry.arguments.push_str(&args_delta);
                            let _ = chunk_tx.send(ProviderStreamChunk::ToolCallDelta {
                                index: tc_delta.index,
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
                cached_input_tokens: u.prompt_tokens_details.map_or(0, |d| d.cached_tokens),
                reasoning_tokens: u
                    .completion_tokens_details
                    .map_or(0, |d| d.reasoning_tokens),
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
                    if let Some(text) = &m.content {
                        if !text.is_empty() {
                            input_items.push(json!({
                                "role": "assistant",
                                "content": text,
                            }));
                        }
                    }
                    for tc in &m.tool_calls {
                        input_items.push(json!({
                            "type": "function_call",
                            "call_id": tc.id,
                            "name": tc.name,
                            "arguments": tc.arguments,
                        }));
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
        body.insert("stream".into(), json!(true));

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
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }

        if let Some(temp) = req.temperature {
            body.insert("temperature".into(), json!(temp));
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
    item_id_to_index: BTreeMap<String, usize>,
    usage: TokenUsage,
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
            "response.output_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        self.text.push_str(delta);
                        let _ = chunk_tx.send(ProviderStreamChunk::TextDelta(delta.to_string()));
                    }
                }
            }
            "response.reasoning_summary_text.delta" => {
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
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let item_id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or(&item_id)
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if !item_id.is_empty() {
                            self.item_id_to_index.insert(item_id, output_index);
                        }
                        self.tool_calls.insert(
                            output_index,
                            PartialToolCall {
                                id: call_id.clone(),
                                name: name.clone(),
                                arguments: String::new(),
                            },
                        );
                        let _ = chunk_tx.send(ProviderStreamChunk::ToolCallStarted {
                            index: output_index,
                            id: call_id,
                            name,
                        });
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
            "response.output_item.done" => {
                let output_index = payload
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if let Some(item) = payload.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let entry = self.tool_calls.entry(output_index).or_default();
                        if let Some(call_id) = item.get("call_id").and_then(Value::as_str) {
                            entry.id = call_id.to_string();
                        }
                        if let Some(name) = item.get("name").and_then(Value::as_str) {
                            entry.name = name.to_string();
                        }
                        if entry.arguments.is_empty() {
                            if let Some(args) = item.get("arguments").and_then(Value::as_str) {
                                entry.arguments = args.to_string();
                            }
                        }
                    }
                }
            }
            "response.completed" => {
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

pub struct ComposedHttpProvider {
    name: String,
    base_url: String,
    api_version: Option<String>,
    default_model: String,
    client: reqwest::Client,
    auth: Arc<dyn AuthStrategy>,
    dialect: Arc<dyn WireDialect>,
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
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(120))
            .user_agent(concat!("harness/", env!("CARGO_PKG_VERSION")))
            .build()?;

        Ok(Self {
            name: name.into(),
            base_url: base_url.into(),
            api_version,
            default_model: default_model.into(),
            client,
            auth,
            dialect,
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
        let dialect: Arc<dyn WireDialect> = match dialect_kind {
            OpenAiDialectKind::OpenaiChat => Arc::new(OpenAiChatDialect),
            OpenAiDialectKind::OpenaiResponses => Arc::new(OpenAiResponsesDialect),
        };
        let base_url = base_url_override.unwrap_or_else(|| "https://api.openai.com/v1".into());
        Self::new("openai", base_url, None, model, auth, dialect)
    }

    /// Reads `OPENAI_API_KEY` directly from the environment.
    pub fn openai_from_env(
        model: impl Into<String>,
        dialect_kind: OpenAiDialectKind,
        base_url_override: Option<String>,
    ) -> Result<Self, ProviderError> {
        let auth = Arc::new(BearerTokenAuth::from_env("OPENAI_API_KEY")?);
        let dialect: Arc<dyn WireDialect> = match dialect_kind {
            OpenAiDialectKind::OpenaiChat => Arc::new(OpenAiChatDialect),
            OpenAiDialectKind::OpenaiResponses => Arc::new(OpenAiResponsesDialect),
        };
        let base_url = base_url_override
            .or_else(|| std::env::var("OPENAI_BASE_URL").ok())
            .unwrap_or_else(|| "https://api.openai.com/v1".into());
        Self::new("openai", base_url, None, model, auth, dialect)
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
        request: CompletionRequest,
        chunk_tx: mpsc::UnboundedSender<ProviderStreamChunk>,
    ) -> Result<ProviderResponse, ProviderError> {
        let url = self
            .dialect
            .endpoint_url(&self.base_url, self.api_version.as_deref());
        let body = self.dialect.build_request_body(&request);

        let mut attempt = 0usize;
        let response = loop {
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
                        break resp;
                    }

                    let status_code = status.as_u16();
                    let retryable = matches!(status_code, 429 | 500 | 502 | 503 | 504);
                    let retry_after_ms = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(|secs| secs.min(10) * 1000);

                    let raw_err = resp.text().await.unwrap_or_default();
                    let clean_msg = extract_api_error_message(&raw_err);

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
        let mut accumulator = self.dialect.new_stream_accumulator();
        let mut byte_stream = response.bytes_stream();

        while let Some(next_bytes) = byte_stream.next().await {
            let chunk = next_bytes?;
            let frames = decoder.push_bytes(&chunk)?;
            for frame in frames {
                if accumulator.on_sse_frame(frame, &chunk_tx)? {
                    return accumulator.finalize();
                }
            }
        }

        if let Some(trailing) = decoder.finish() {
            let _ = accumulator.on_sse_frame(trailing, &chunk_tx)?;
        }

        accumulator.finalize()
    }
}

fn extract_api_error_message(raw_body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw_body) {
        if let Some(msg) = val.pointer("/error/message").and_then(Value::as_str) {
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
        assert_eq!(resp.usage.total_tokens, 125);
    }
}
