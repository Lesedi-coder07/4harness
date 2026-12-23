//! `4harness acp`: an Agent Client Protocol (v1) server on stdin and stdout.
//!
//! Editors and apps such as T3 Code and Zed start this as a subprocess and drive it with
//! newline-delimited JSON-RPC. Nothing else may be written to stdout.
//! Specification: <https://agentclientprotocol.com/protocol/v1/overview>

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harness_core::{EngineError, HarnessEngine, TurnOutcome};
use harness_policy::CAN_RUN_ANYTHING;
use harness_proto::{
    ApprovalRequest, ReasoningEffort, SessionEvent, ToolCall, ToolResult, TurnStreamEvent,
    MCP_TOOL_PREFIX,
};
use harness_providers::ComposedHttpProvider;
use harness_storage::StorageError;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, Notify, OnceCell};

use crate::endpoint::Endpoint;
use crate::mcp::{self, McpSettings};
use crate::tui::grant_key;

const PROTOCOL_VERSION: u32 = 1;
/// Starting a session must not hang on a slow or missing model list.
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a stopped turn gets to hand over its last events.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const APPROVER: &str = "acp-client";

const EFFORTS: [ReasoningEffort; 6] = [
    ReasoningEffort::None,
    ReasoningEffort::Minimal,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::Xhigh,
];
const DEFAULT_EFFORT: &str = "default";

/// An engine of its own for each session: effort and wire dialect are engine-wide settings.
pub struct Backend {
    pub engine: Arc<HarnessEngine>,
    /// Absent only in tests.
    pub provider: Option<Arc<ComposedHttpProvider>>,
}

type OpenBackend = dyn Fn(&Path) -> anyhow::Result<Backend> + Send + Sync;

pub struct AcpOptions {
    pub endpoint: Endpoint,
    /// Opens the engine and session database for a working directory.
    pub open: Box<OpenBackend>,
    pub mcp: McpSettings,
    pub auto_approve: bool,
}

/// Serves one client until `input` ends.
pub async fn serve<R, W>(options: AcpOptions, mut input: R, mut output: W) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut outgoing) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            let mut line = message.to_string();
            line.push('\n');
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                break;
            }
        }
    });
    let server = Arc::new(Server {
        options,
        peer: Peer {
            out,
            pending: Mutex::default(),
            next_id: AtomicU64::new(1),
        },
        initialized: AtomicBool::new(false),
        notices: AtomicBool::new(false),
        models: OnceCell::new(),
        sessions: Mutex::default(),
    });

    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).await? == 0 {
            break;
        }
        if !line.trim_ascii().is_empty() {
            server.receive(&line).await;
        }
    }

    // The client is gone, so nobody can approve or stop anything any more.
    let sessions: Vec<_> = lock(&server.sessions).drain().map(|(_, s)| s).collect();
    for session in sessions {
        session.stop().await;
    }
    drop(server);
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, writer).await;
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().expect("acp lock poisoned")
}

// ---------------------------------------------------------------------------
// JSON-RPC
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(-32600, message)
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    fn internal(err: impl std::fmt::Display) -> Self {
        Self::new(-32603, format!("{err:#}"))
    }

    fn unknown_session(session_id: &str) -> Self {
        Self {
            data: Some(json!({ "sessionId": session_id })),
            ..Self::new(-32002, format!("session `{session_id}` not found"))
        }
    }

    fn to_json(&self) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(data) = &self.data {
            error["data"] = data.clone();
        }
        error
    }
}

impl From<EngineError> for RpcError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::Storage(StorageError::SessionNotFound(id)) => Self::unknown_session(&id),
            err => Self::internal(err),
        }
    }
}

type RpcResult = Result<Value, RpcError>;

/// The client's end of the connection.
struct Peer {
    out: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Option<Value>>>>,
    next_id: AtomicU64,
}

impl Peer {
    fn send(&self, message: Value) {
        // Fails only when the client is gone, which also ends the read loop.
        let _ = self.out.send(message);
    }

    fn respond(&self, id: Value, result: RpcResult) {
        self.send(match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(err) => json!({ "jsonrpc": "2.0", "id": id, "error": err.to_json() }),
        });
    }

    fn update(&self, session_id: &str, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": session_id, "update": update },
        }));
    }

    /// Asks the client something. `None` means it answered with an error or not at all.
    async fn request(&self, method: &str, params: Value) -> Option<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        rx.await.ok().flatten()
    }

    fn resolve(&self, message: &Value) {
        let waiting = message["id"]
            .as_u64()
            .and_then(|id| lock(&self.pending).remove(&id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(message.get("result").cloned());
        }
    }
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|err| RpcError::invalid_params(err.to_string()))
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupParams {
    session_id: Option<String>,
    cwd: PathBuf,
    #[serde(default)]
    mcp_servers: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionParams {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptParams {
    session_id: String,
    prompt: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigParams {
    session_id: String,
    config_id: String,
    value: Value,
}

struct Server {
    options: AcpOptions,
    peer: Peer,
    initialized: AtomicBool,
    /// Whether the client can show `notice` updates.
    notices: AtomicBool,
    models: OnceCell<Vec<String>>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl Server {
    /// Handles one message. Slow work moves to a task, so a cancellation or an approval is
    /// always read promptly; the rest runs here to keep the client's order.
    async fn receive(self: &Arc<Self>, line: &[u8]) {
        let mut message: Value = match serde_json::from_slice(line) {
            Ok(message) => message,
            Err(err) => {
                let err = RpcError::new(-32700, format!("invalid JSON: {err}"));
                return self.peer.respond(Value::Null, Err(err));
            }
        };
        let params = message["params"].take();
        let id = message.get("id").cloned();
        let Some(method) = message["method"].as_str() else {
            if message.get("result").is_some() || message.get("error").is_some() {
                self.peer.resolve(&message);
            } else {
                let err = RpcError::invalid_request("not a JSON-RPC message");
                self.peer.respond(id.unwrap_or(Value::Null), Err(err));
            }
            return;
        };
        let Some(id) = id else {
            if method == "session/cancel" {
                if let Ok(SessionParams { session_id }) = parse(params) {
                    if let Ok(session) = self.session(&session_id) {
                        session.cancel();
                    }
                }
            }
            return;
        };
        if method != "initialize" && !self.initialized.load(Ordering::Relaxed) {
            let err = RpcError::invalid_request("call `initialize` first");
            return self.peer.respond(id, Err(err));
        }

        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "session/new" | "session/load" | "session/resume" => {
                let server = self.clone();
                let method = method.to_string();
                tokio::spawn(async move {
                    match server.set_up(&method, params).await {
                        Ok((session_id, result, mut mcp_problems)) => {
                            // A new session's ID means nothing to the client before this.
                            server.peer.respond(id, Ok(result));
                            while let Some(problem) = mcp_problems.recv().await {
                                server.warn_about_mcp(&session_id, &problem);
                            }
                        }
                        Err(err) => server.peer.respond(id, Err(err)),
                    }
                });
                return;
            }
            "session/prompt" => match self.start_prompt(params, id.clone()) {
                Ok(()) => return, // The turn answers when it ends.
                Err(err) => Err(err),
            },
            "session/set_config_option" => self.set_config(params).await,
            "session/close" => {
                let server = self.clone();
                tokio::spawn(async move {
                    let result = server.close(params).await;
                    server.peer.respond(id, result);
                });
                return;
            }
            other => Err(RpcError::new(
                -32601,
                format!("method `{other}` not supported"),
            )),
        };
        self.peer.respond(id, result);
    }

    fn initialize(&self, params: &Value) -> Value {
        let notices = params["clientCapabilities"]["session"]["notices"].is_object();
        self.notices.store(notices, Ordering::Relaxed);
        self.initialized.store(true, Ordering::Relaxed);
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": { "image": false, "audio": false, "embeddedContext": true },
                "mcpCapabilities": { "http": true, "sse": false },
                "sessionCapabilities": { "resume": {}, "close": {} },
            },
            "agentInfo": {
                "name": "4harness",
                "title": "4Harness",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "authMethods": [],
        })
    }

    fn session(&self, session_id: &str) -> Result<Arc<Session>, RpcError> {
        lock(&self.sessions)
            .get(session_id)
            .cloned()
            .ok_or_else(|| RpcError::unknown_session(session_id))
    }

    /// `session/new`, `session/load`, and `session/resume`. Returns the session's ID, the
    /// response, and problems with MCP servers, which connect in the background.
    async fn set_up(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(String, Value, mpsc::UnboundedReceiver<String>), RpcError> {
        let params: SetupParams = parse(params)?;
        if !params.cwd.is_absolute() {
            return Err(RpcError::invalid_params("`cwd` must be an absolute path"));
        }
        let cwd = std::fs::canonicalize(&params.cwd)
            .ok()
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| {
                RpcError::invalid_params(format!("`{}` is not a directory", params.cwd.display()))
            })?;
        self.options
            .endpoint
            .require_key()
            .map_err(|err| RpcError::new(-32000, err.to_string()))?;

        let existing = match (method, params.session_id) {
            ("session/new", _) => None,
            (_, Some(id)) => Some(id),
            (_, None) => return Err(RpcError::invalid_params("missing field `sessionId`")),
        };
        if let Some(active) = existing.as_deref().and_then(|id| self.session(id).ok()) {
            if active.transcript.try_lock().is_err() {
                return Err(RpcError::invalid_request("the session is running a turn"));
            }
        }

        let backend = (self.options.open)(&cwd).map_err(RpcError::internal)?;
        let engine = backend.engine;
        let id = match existing {
            Some(id) => id,
            None => {
                let model = &self.options.endpoint.model;
                engine.create_session(&cwd, Some(model), None).await?
            }
        };
        let summary = engine.get_session(&id).await?;
        if Path::new(&summary.workspace_root) != cwd {
            return Err(RpcError::invalid_params(format!(
                "session `{id}` belongs to `{}`",
                summary.workspace_root
            )));
        }

        let servers = self.options.mcp.plan_with_client(&params.mcp_servers, &cwd);
        let mcp_problems = mcp::attach(&engine, servers).await;

        let mut transcript = Transcript::new(id.clone(), cwd);
        if method == "session/load" {
            let events = engine.store().load_events(&id).await;
            for envelope in events.map_err(EngineError::from)? {
                transcript.replay(&self.peer, &envelope.event_id, envelope.event);
            }
            transcript.fail_open_calls(&self.peer);
        }
        let mut models = self.list_models(backend.provider.as_deref()).await;
        if !models.contains(&summary.model) {
            models.insert(0, summary.model.clone());
        }
        let session = Arc::new(Session {
            id: id.clone(),
            engine,
            provider: backend.provider,
            models,
            model: Mutex::new(summary.model),
            transcript: Arc::new(tokio::sync::Mutex::new(transcript)),
            cancel: Mutex::default(),
        });
        let options = session.config_options();
        lock(&self.sessions).insert(id.clone(), session);

        let mut result = json!({ "configOptions": options });
        if method == "session/new" {
            result["sessionId"] = json!(id);
        }
        Ok((id, result, mcp_problems))
    }

    fn warn_about_mcp(&self, session_id: &str, problem: &str) {
        tracing::warn!("{problem}");
        if self.notices.load(Ordering::Relaxed) {
            self.peer.update(
                session_id,
                json!({
                    "sessionUpdate": "notice",
                    "severity": "warning",
                    "title": "MCP server unavailable",
                    "description": problem,
                }),
            );
        }
    }

    /// The endpoint's models, or none if it has no list. Only a successful answer is kept.
    async fn list_models(&self, provider: Option<&ComposedHttpProvider>) -> Vec<String> {
        let Some(provider) = provider else {
            return Vec::new();
        };
        let fetch = || async {
            match tokio::time::timeout(MODEL_LIST_TIMEOUT, provider.list_models()).await {
                Ok(Ok(models)) => Ok(models),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("timed out".to_string()),
            }
        };
        match self.models.get_or_try_init(fetch).await {
            Ok(models) => models.clone(),
            Err(err) => {
                tracing::warn!("could not list models: {err}");
                Vec::new()
            }
        }
    }

    async fn set_config(&self, params: Value) -> RpcResult {
        let params: ConfigParams = parse(params)?;
        let session = self.session(&params.session_id)?;
        let value = params
            .value
            .as_str()
            .ok_or_else(|| RpcError::invalid_params("`value` must be a string"))?;
        let unknown = || {
            RpcError::invalid_params(format!(
                "unknown value `{value}` for `{}`",
                params.config_id
            ))
        };
        match params.config_id.as_str() {
            "model" => {
                if !session.models.iter().any(|m| m == value) {
                    return Err(unknown());
                }
                *lock(&session.model) = value.to_string();
                // A running turn finishes on its model; the next one picks this up.
                if let Ok(_idle) = session.transcript.try_lock() {
                    session.apply_model(&self.options.endpoint).await?;
                }
            }
            "reasoning_effort" => {
                let effort = EFFORTS.into_iter().find(|e| e.as_str() == value);
                if effort.is_none() && value != DEFAULT_EFFORT {
                    return Err(unknown());
                }
                session.engine.set_reasoning_effort(effort);
            }
            other => {
                return Err(RpcError::invalid_params(format!(
                    "unknown option `{other}`"
                )))
            }
        }
        Ok(json!({ "configOptions": session.config_options() }))
    }

    async fn close(&self, params: Value) -> RpcResult {
        let SessionParams { session_id } = parse(params)?;
        let session = lock(&self.sessions).remove(&session_id);
        if let Some(session) = session {
            session.stop().await;
        }
        Ok(json!({}))
    }

    /// Starts a turn, which answers request `id` itself.
    fn start_prompt(self: &Arc<Self>, params: Value, id: Value) -> Result<(), RpcError> {
        let params: PromptParams = parse(params)?;
        let session = self.session(&params.session_id)?;
        let prompt = prompt_text(&params.prompt)?;
        let mut transcript = session
            .transcript
            .clone()
            .try_lock_owned()
            .map_err(|_| RpcError::invalid_request("the session is already running a turn"))?;
        let cancel = Arc::new(Notify::new());
        *lock(&session.cancel) = Some(cancel.clone());

        let server = self.clone();
        tokio::spawn(async move {
            let (_, mut events) = mpsc::unbounded_channel();
            let turn = server.run_turn(&session, &prompt, &mut transcript, &mut events);
            let result = tokio::select! {
                biased;
                () = cancel.notified() => Ok("cancelled"),
                result = turn => result,
            };
            // Dropping a cancelled turn killed its command; events it already sent still count.
            let drain = async {
                while let Some(event) = events.recv().await {
                    transcript.event(&server.peer, event);
                }
            };
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, drain).await;
            transcript.fail_open_calls(&server.peer);

            // The client may send its next prompt as soon as it has the answer.
            *lock(&session.cancel) = None;
            drop(transcript);
            let result = result.map(|reason| json!({ "stopReason": reason }));
            server.peer.respond(id, result);
        });
        Ok(())
    }

    /// Runs a turn, asking the client at each gate, and returns the stop reason.
    async fn run_turn(
        &self,
        session: &Session,
        prompt: &str,
        transcript: &mut Transcript,
        events: &mut mpsc::UnboundedReceiver<TurnStreamEvent>,
    ) -> Result<&'static str, RpcError> {
        session.apply_model(&self.options.endpoint).await?;
        let mut answer: Option<(String, bool)> = None;
        loop {
            let (tx, rx) = mpsc::unbounded_channel();
            *events = rx;
            let step = async {
                match &answer {
                    None => session.engine.run_turn(&session.id, prompt, Some(tx)).await,
                    Some((approval_id, approved)) => {
                        session
                            .engine
                            .resolve_approval(
                                &session.id,
                                approval_id,
                                *approved,
                                APPROVER,
                                None,
                                Some(tx),
                            )
                            .await
                    }
                }
            };
            let outcome = {
                let mut step = std::pin::pin!(step);
                loop {
                    tokio::select! {
                        biased;
                        Some(event) = events.recv() => transcript.event(&self.peer, event),
                        outcome = &mut step => break outcome,
                    }
                }
            };
            while let Ok(event) = events.try_recv() {
                transcript.event(&self.peer, event);
            }
            match outcome {
                Ok(TurnOutcome::Completed { .. }) => return Ok("end_turn"),
                Ok(TurnOutcome::PausedForApproval { approval, .. }) => {
                    match self.ask(transcript, &approval).await {
                        Some(approved) => answer = Some((approval.approval_id, approved)),
                        None => return Ok("cancelled"),
                    }
                }
                Err(EngineError::MaxStepsExceeded(_)) => return Ok("max_turn_requests"),
                Err(err) => return Err(err.into()),
            }
        }
    }

    /// Whether the user approves. `None` means they cancelled the turn. Anything that is not
    /// clearly an approval is a rejection.
    async fn ask(&self, transcript: &mut Transcript, approval: &ApprovalRequest) -> Option<bool> {
        let grant = grant_key(approval);
        if self.options.auto_approve || transcript.grants.contains(&grant) {
            return Some(true);
        }
        let always = if approval.reason.contains(CAN_RUN_ANYTHING) {
            "Allow this exact call for this session".to_string()
        } else {
            format!(
                "Allow `{}` for this session when: {}",
                approval.tool_call.name, approval.reason
            )
        };
        let mut call = transcript.describe(&approval.tool_call);
        call["status"] = json!("pending");
        call["content"] = json!([text_content(&format!(
            "Needs approval: {}",
            approval.reason
        ))]);
        let answer = self
            .peer
            .request(
                "session/request_permission",
                json!({
                    "sessionId": transcript.session_id,
                    "toolCall": call,
                    "options": [
                        { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                        { "optionId": "allow-always", "name": always, "kind": "allow_always" },
                        { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" },
                    ],
                }),
            )
            .await
            .unwrap_or_default();
        let outcome = &answer["outcome"];
        match (outcome["outcome"].as_str(), outcome["optionId"].as_str()) {
            (Some("cancelled"), _) => None,
            (Some("selected"), Some("allow-once")) => Some(true),
            (Some("selected"), Some("allow-always")) => {
                transcript.grants.insert(grant);
                Some(true)
            }
            _ => Some(false),
        }
    }
}

struct Session {
    id: String,
    engine: Arc<HarnessEngine>,
    provider: Option<Arc<ComposedHttpProvider>>,
    models: Vec<String>,
    /// The chosen model, which a running turn does not use yet.
    model: Mutex<String>,
    /// Held for as long as a turn runs.
    transcript: Arc<tokio::sync::Mutex<Transcript>>,
    /// Stops the running turn.
    cancel: Mutex<Option<Arc<Notify>>>,
}

impl Session {
    fn cancel(&self) {
        if let Some(cancel) = lock(&self.cancel).as_ref() {
            cancel.notify_one();
        }
    }

    /// Cancels the running turn and waits for it to end.
    async fn stop(&self) {
        self.cancel();
        let _ = self.transcript.lock().await;
    }

    async fn apply_model(&self, endpoint: &Endpoint) -> Result<(), RpcError> {
        let model = lock(&self.model).clone();
        self.engine
            .store()
            .update_session_model(&self.id, &model)
            .await
            .map_err(EngineError::from)?;
        if let Some(provider) = &self.provider {
            endpoint.sync_dialect(provider, &model).await;
        }
        Ok(())
    }

    fn config_options(&self) -> Value {
        let models: Vec<Value> = self
            .models
            .iter()
            .map(|m| json!({ "value": m, "name": m }))
            .collect();
        let effort = self.engine.reasoning_effort();
        let mut efforts = vec![json!({ "value": DEFAULT_EFFORT, "name": "Default" })];
        efforts.extend(EFFORTS.map(|e| json!({ "value": e.as_str(), "name": e.as_str() })));
        json!([
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": *lock(&self.model),
                "options": models,
            },
            {
                "id": "reasoning_effort",
                "name": "Reasoning effort",
                "category": "thought_level",
                "type": "select",
                "currentValue": effort.map_or(DEFAULT_EFFORT, ReasoningEffort::as_str),
                "options": efforts,
            },
        ])
    }
}

// ---------------------------------------------------------------------------
// Conversation -> `session/update`
// ---------------------------------------------------------------------------

/// Reports one session's conversation to the client, live or replayed.
struct Transcript {
    session_id: String,
    workspace: PathBuf,
    /// Unfinished tool calls: the model's ID to the ID the client knows.
    open: HashMap<String, String>,
    /// Every ID the client has seen. Some model servers reuse IDs; ACP does not allow it.
    used: HashSet<String>,
    /// Groups streamed text into messages.
    message_id: Option<String>,
    /// What the user allowed for the rest of the session.
    grants: HashSet<(String, String)>,
}

impl Transcript {
    fn new(session_id: String, workspace: PathBuf) -> Self {
        Self {
            session_id,
            workspace,
            open: HashMap::new(),
            used: HashSet::new(),
            message_id: None,
            grants: HashSet::new(),
        }
    }

    fn event(&mut self, peer: &Peer, event: TurnStreamEvent) {
        match event {
            TurnStreamEvent::TurnStarted { .. } => self.message_id = None,
            TurnStreamEvent::ReasoningDelta { delta } => {
                self.chunk(peer, "agent_thought_chunk", None, &delta);
            }
            TurnStreamEvent::TextDelta { delta } => {
                let id = self
                    .message_id
                    .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
                    .clone();
                self.chunk(peer, "agent_message_chunk", Some(&id), &delta);
            }
            // Arguments can take a while to stream, so show the call before they are complete.
            TurnStreamEvent::ToolCallStarted { id, name, .. } if !id.is_empty() => {
                self.message_id = None;
                if !self.open.contains_key(&id) {
                    let update = json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": self.open_call(&id),
                        "title": name,
                        "name": name,
                        "kind": tool_kind(&name),
                        "status": "pending",
                    });
                    peer.update(&self.session_id, update);
                }
            }
            TurnStreamEvent::ToolCallReady { tool_call } => self.call_ready(peer, &tool_call),
            TurnStreamEvent::ToolExecutionStarted { tool_call_id, .. } => {
                if let Some(id) = self.open.get(&tool_call_id) {
                    let update = json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": id,
                        "status": "in_progress",
                    });
                    peer.update(&self.session_id, update);
                }
            }
            TurnStreamEvent::ToolExecutionCompleted { result } => self.call_done(peer, &result),
            _ => {}
        }
    }

    /// Reports an event from the session log the way it first appeared.
    fn replay(&mut self, peer: &Peer, event_id: &str, event: SessionEvent) {
        match event {
            SessionEvent::UserMessage { content, .. } => {
                self.fail_open_calls(peer);
                self.chunk(peer, "user_message_chunk", Some(event_id), &content);
            }
            SessionEvent::AssistantResponse {
                content,
                tool_calls,
                reasoning_items,
                ..
            } => {
                for part in reasoning_items.iter().flat_map(|item| &item.summary) {
                    self.chunk(peer, "agent_thought_chunk", None, &part.text);
                }
                if let Some(content) = content {
                    self.chunk(peer, "agent_message_chunk", Some(event_id), &content);
                }
                for call in &tool_calls {
                    self.call_ready(peer, call);
                }
            }
            SessionEvent::ToolExecuted { result, .. } => self.call_done(peer, &result),
            _ => {}
        }
    }

    fn chunk(&self, peer: &Peer, kind: &str, message_id: Option<&str>, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut update = json!({
            "sessionUpdate": kind,
            "content": { "type": "text", "text": text },
        });
        if let Some(id) = message_id {
            update["messageId"] = json!(id);
        }
        peer.update(&self.session_id, update);
    }

    /// Picks the client's ID for a new call.
    fn open_call(&mut self, id: &str) -> String {
        let mut unique = id.to_string();
        let mut n = 1;
        while !self.used.insert(unique.clone()) {
            n += 1;
            unique = format!("{id}#{n}");
        }
        self.open.insert(id.to_string(), unique.clone());
        unique
    }

    fn call_ready(&mut self, peer: &Peer, call: &ToolCall) {
        self.message_id = None;
        let known = self.open.contains_key(&call.id);
        if !known {
            self.open_call(&call.id);
        }
        let mut update = self.describe(call);
        update["sessionUpdate"] = json!(if known {
            "tool_call_update"
        } else {
            "tool_call"
        });
        update["status"] = json!("pending");
        peer.update(&self.session_id, update);
    }

    /// The fields of a tool call that say what it will do.
    fn describe(&self, call: &ToolCall) -> Value {
        let args = call
            .parse_arguments()
            .unwrap_or_else(|_| json!(call.arguments));
        let mut fields = json!({
            "toolCallId": self.open.get(&call.id).unwrap_or(&call.id),
            "title": tool_title(&call.name, &args),
            "name": call.name,
            "kind": tool_kind(&call.name),
        });
        if let Some(path) = args["path"].as_str() {
            let mut location = json!({ "path": self.workspace.join(path) });
            if let Some(line) = args["start_line"].as_u64() {
                location["line"] = json!(line);
            }
            fields["locations"] = json!([location]);
        }
        fields["rawInput"] = args;
        fields
    }

    fn call_done(&mut self, peer: &Peer, result: &ToolResult) {
        let Some(id) = self.open.remove(&result.tool_call_id) else {
            return;
        };
        let mut content = match &result.diff {
            Some(diff) => diff_contents(&self.workspace, diff),
            None => Vec::new(),
        };
        if content.is_empty() && !result.output.is_empty() {
            // Clients render text as Markdown, which web pages already are.
            content.push(if result.name.starts_with("web_") {
                text_content(&result.output)
            } else {
                text_content(&fenced(&result.output))
            });
        }
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": if result.is_error { "failed" } else { "completed" },
            "content": content,
            "rawOutput": result.output,
        });
        peer.update(&self.session_id, update);
    }

    /// Calls that will never finish, because the turn was stopped or failed.
    fn fail_open_calls(&mut self, peer: &Peer) {
        for (_, id) in self.open.drain() {
            let update = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": "failed",
            });
            peer.update(&self.session_id, update);
        }
    }
}

fn text_content(text: &str) -> Value {
    json!({ "type": "content", "content": { "type": "text", "text": text } })
}

/// A code block whose fence is longer than any run of backticks inside it.
fn fenced(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{}\n{fence}", text.trim_end_matches('\n'))
}

fn tool_kind(name: &str) -> &'static str {
    match name {
        "read_file" | "list_dir" => "read",
        "grep_search" => "search",
        "write_file" | "edit_file" => "edit",
        "bash" => "execute",
        "web_fetch" | "web_search" => "fetch",
        _ => "other",
    }
}

fn tool_title(name: &str, args: &Value) -> String {
    let arg = |key: &str| args[key].as_str().filter(|v| !v.is_empty());
    let title = match name {
        "read_file" => arg("path").map(|p| format!("Read {p}")),
        "list_dir" => Some(format!("List {}", arg("path").unwrap_or("."))),
        "grep_search" => arg("pattern").map(|p| format!("Search for {p}")),
        "write_file" => arg("path").map(|p| format!("Write {p}")),
        "edit_file" => arg("path").map(|p| format!("Edit {p}")),
        "bash" => arg("command").map(str::to_string),
        "web_fetch" => arg("url").map(|u| format!("Fetch {u}")),
        "web_search" => arg("query").map(|q| format!("Search the web for {q}")),
        // `mcp__<server>__<tool>`
        _ => name
            .strip_prefix(MCP_TOOL_PREFIX)
            .and_then(|rest| rest.split_once("__"))
            .map(|(server, tool)| format!("{server}: {tool}")),
    };
    title.unwrap_or_else(|| name.to_string())
}

/// Turns the tools' unified diff into one ACP diff for each hunk.
fn diff_contents(workspace: &Path, diff: &str) -> Vec<Value> {
    let mut path = PathBuf::new();
    // (whether the file had no content before, old text, new text)
    let mut hunks: Vec<(bool, String, String)> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("@@") {
            hunks.push((line.starts_with("@@ -0,0 "), String::new(), String::new()));
            continue;
        }
        let Some((_, old, new)) = hunks.last_mut() else {
            if let Some(name) = line.strip_prefix("+++ b/") {
                path = workspace.join(name.trim_end_matches('\n'));
            }
            continue;
        };
        match line.split_at_checked(1) {
            Some((" ", text)) => {
                old.push_str(text);
                new.push_str(text);
            }
            Some(("-", text)) => old.push_str(text),
            Some(("+", text)) => new.push_str(text),
            _ => {} // "\ No newline at end of file"
        }
    }
    hunks
        .into_iter()
        .map(|(created, old, new)| {
            json!({
                "type": "diff",
                "path": path,
                "oldText": if created { Value::Null } else { json!(old) },
                "newText": new,
            })
        })
        .collect()
}

/// Flattens a prompt into the text the engine takes.
fn prompt_text(blocks: &[Value]) -> Result<String, RpcError> {
    let mut text = String::new();
    // Clients put mentions in the middle of sentences, so links stay inline.
    let mut attachments = String::new();
    for block in blocks {
        let missing = || RpcError::invalid_params("malformed content block in `prompt`");
        match block["type"].as_str() {
            Some("text") => text.push_str(block["text"].as_str().ok_or_else(missing)?),
            Some("resource_link") => {
                let uri = block["uri"].as_str().ok_or_else(missing)?;
                text.push_str(&format!("`{}`", readable_uri(uri)));
            }
            Some("resource") => {
                let resource = &block["resource"];
                let uri = readable_uri(resource["uri"].as_str().ok_or_else(missing)?);
                let Some(body) = resource["text"].as_str() else {
                    return Err(RpcError::invalid_params(format!(
                        "`{uri}` is not text; only text attachments are supported"
                    )));
                };
                text.push_str(&format!("`{uri}`"));
                attachments.push_str(&format!("\n\nContents of `{uri}`:\n{}", fenced(body)));
            }
            Some(kind) => {
                return Err(RpcError::invalid_params(format!(
                    "`{kind}` content is not supported; send text or files"
                )))
            }
            None => return Err(missing()),
        }
    }
    text.push_str(&attachments);
    if text.trim().is_empty() {
        return Err(RpcError::invalid_params("the prompt is empty"));
    }
    Ok(text)
}

/// The path for a `file:` URI, which is what the agent's tools take, or else the URI.
fn readable_uri(uri: &str) -> String {
    url::Url::parse(uri)
        .ok()
        .filter(|url| url.scheme() == "file")
        .and_then(|url| url.to_file_path().ok())
        .map_or_else(|| uri.to_string(), |path| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, FromArgMatches};
    use harness_core::EngineConfig;
    use harness_policy::{EnterprisePolicyEngine, SecretRedactor};
    use harness_proto::TokenUsage;
    use harness_providers::{ProviderResponse, ScriptedMockProvider};
    use harness_sandbox::{select_sandbox, SandboxMode};
    use harness_storage::SqliteEventStore;
    use harness_tools::ToolRegistry;
    use tokio::io::{BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};

    fn call(id: &str, name: &str, args: Value) -> ProviderResponse {
        ProviderResponse {
            content: None,
            tool_calls: vec![ToolCall {
                id: id.into(),
                name: name.into(),
                arguments: args.to_string(),
                item_id: None,
                extra: None,
            }],
            reasoning_items: vec![],
            usage: TokenUsage::default(),
        }
    }

    fn say(text: &str) -> ProviderResponse {
        ProviderResponse {
            content: Some(text.into()),
            tool_calls: vec![],
            reasoning_items: vec![],
            usage: TokenUsage::default(),
        }
    }

    struct Client {
        workspace: tempfile::TempDir,
        input: WriteHalf<DuplexStream>,
        output: Lines<BufReader<ReadHalf<DuplexStream>>>,
        next_id: u64,
    }

    impl Client {
        async fn start(script: Vec<ProviderResponse>) -> Self {
            let workspace = tempfile::tempdir().unwrap();
            let args = ["4harness", "--api-key", "test-key", "--model", "mock"];
            let matches = crate::Cli::command().get_matches_from(args);
            let cli = crate::Cli::from_arg_matches(&matches).unwrap();
            let store = Arc::new(SqliteEventStore::in_memory().unwrap());
            let provider = Arc::new(ScriptedMockProvider::new("mock", script));
            let options = AcpOptions {
                endpoint: cli.endpoint.resolve(&matches, None, &[]).unwrap(),
                open: Box::new(move |_| {
                    Ok(Backend {
                        engine: Arc::new(HarnessEngine::new(
                            store.clone(),
                            provider.clone(),
                            Arc::new(EnterprisePolicyEngine::default()),
                            Arc::new(SecretRedactor::new()),
                            ToolRegistry::with_builtin_defaults(),
                            select_sandbox(SandboxMode::Scoped),
                            EngineConfig::default(),
                        )),
                        provider: None,
                    })
                }),
                mcp: McpSettings {
                    enabled: true,
                    ..McpSettings::default()
                },
                auto_approve: false,
            };
            let (ours, theirs) = tokio::io::duplex(1 << 20);
            let (read, write) = tokio::io::split(theirs);
            tokio::spawn(serve(options, BufReader::new(read), write));
            let (read, input) = tokio::io::split(ours);
            let mut client = Self {
                workspace,
                input,
                output: BufReader::new(read).lines(),
                next_id: 100,
            };
            let init = client
                .call("initialize", json!({ "protocolVersion": 1 }))
                .await;
            assert_eq!(init["result"]["protocolVersion"], 1);
            client
        }

        async fn send(&mut self, message: Value) {
            let line = format!("{message}\n");
            self.input.write_all(line.as_bytes()).await.unwrap();
        }

        async fn request(&mut self, method: &str, params: Value) -> u64 {
            self.next_id += 1;
            let id = self.next_id;
            self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
                .await;
            id
        }

        async fn receive(&mut self) -> Value {
            let line = tokio::time::timeout(Duration::from_secs(10), self.output.next_line());
            let line = line.await.expect("timed out").unwrap().expect("closed");
            serde_json::from_str(&line).unwrap()
        }

        /// Reads up to and including the first message that `found` accepts.
        async fn read_until(&mut self, found: impl Fn(&Value) -> bool) -> Vec<Value> {
            let mut messages = Vec::new();
            loop {
                messages.push(self.receive().await);
                if found(messages.last().unwrap()) {
                    return messages;
                }
            }
        }

        async fn answer_to(&mut self, id: u64) -> (Vec<Value>, Value) {
            let mut messages = self.read_until(|m| m["id"] == id).await;
            let answer = messages.pop().unwrap();
            (messages, answer)
        }

        async fn call(&mut self, method: &str, params: Value) -> Value {
            let id = self.request(method, params).await;
            self.answer_to(id).await.1
        }

        async fn new_session(&mut self) -> String {
            let params = json!({ "cwd": self.workspace.path(), "mcpServers": [] });
            let answer = self.call("session/new", params).await;
            answer["result"]["sessionId"].as_str().unwrap().to_string()
        }

        async fn prompt(&mut self, session: &str, text: &str) -> u64 {
            let prompt = json!([{ "type": "text", "text": text }]);
            self.request(
                "session/prompt",
                json!({ "sessionId": session, "prompt": prompt }),
            )
            .await
        }

        async fn permission_request(&mut self) -> Value {
            self.read_until(|m| m["method"] == "session/request_permission")
                .await
                .pop()
                .unwrap()
        }

        async fn choose(&mut self, request: &Value, option: &str) {
            let outcome = json!({ "outcome": "selected", "optionId": option });
            self.send(json!({
                "jsonrpc": "2.0", "id": request["id"], "result": { "outcome": outcome },
            }))
            .await;
        }
    }

    fn updates(messages: &[Value], kind: &str) -> Vec<Value> {
        messages
            .iter()
            .map(|m| m["params"]["update"].clone())
            .filter(|u| u["sessionUpdate"] == kind)
            .collect()
    }

    #[tokio::test]
    async fn a_turn_reports_edits_and_can_be_replayed() {
        let edit = json!({ "path": "a.txt", "content": "new\n" });
        let mut client = Client::start(vec![
            call("same-id", "write_file", edit),
            call("same-id", "read_file", json!({ "path": "a.txt" })),
            say("Done."),
        ])
        .await;
        let session = client.new_session().await;
        let id = client.prompt(&session, "write it").await;
        let (live, answer) = client.answer_to(id).await;
        assert_eq!(answer["result"]["stopReason"], "end_turn");

        // The model server reused an ID, which the client must not see.
        let calls = updates(&live, "tool_call");
        assert_eq!(calls[0]["toolCallId"], "same-id");
        assert_eq!(calls[1]["toolCallId"], "same-id#2");
        let done: Vec<_> = updates(&live, "tool_call_update")
            .into_iter()
            .filter(|u| u["status"] == "completed")
            .collect();
        assert_eq!(done.len(), 2);
        let diff = &done[0]["content"][0];
        let root = std::fs::canonicalize(client.workspace.path()).unwrap();
        assert_eq!(diff["path"], json!(root.join("a.txt")));
        assert_eq!(diff["oldText"], Value::Null);
        assert_eq!(diff["newText"], "new\n");
        assert_eq!(
            updates(&live, "agent_message_chunk")[0]["content"]["text"],
            "Done."
        );

        let params = json!({ "sessionId": session, "cwd": root, "mcpServers": [] });
        let id = client.request("session/load", params.clone()).await;
        let (replayed, answer) = client.answer_to(id).await;
        assert!(answer["result"]["configOptions"].is_array());
        assert_eq!(updates(&replayed, "user_message_chunk").len(), 1);
        assert_eq!(updates(&replayed, "agent_message_chunk").len(), 1);
        assert_eq!(updates(&replayed, "tool_call").len(), 2);

        let id = client.request("session/resume", params).await;
        let (replayed, answer) = client.answer_to(id).await;
        assert!(replayed.is_empty());
        assert!(answer.get("error").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn servers_from_the_client_offer_gated_tools() {
        // Slow to start, so the turn has to wait for it.
        let server = r#"sleep 0.3
            while read -r line; do
              id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
              case "$line" in
                *'"server/discover"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"no"}}\n' "$id" ;;
                *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"s","version":"1"}}}\n' "$id" ;;
                *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"who","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
                *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"I am %s"}]}}\n' "$id" "$WHO" ;;
              esac
            done"#;
        let script = vec![call("1", "mcp__My-Server__who", json!({})), say("ok")];
        let mut client = Client::start(script).await;
        let notices = json!({ "session": { "notices": {} } });
        let params = json!({ "protocolVersion": 1, "clientCapabilities": notices });
        client.call("initialize", params).await;
        let params = json!({ "cwd": client.workspace.path(), "mcpServers": [
            {
                "name": "My Server",
                "command": "/bin/sh",
                "args": ["-c", server],
                "env": [{ "name": "WHO", "value": "me" }],
            },
            { "type": "sse", "name": "old", "url": "http://localhost/sse", "headers": [] },
        ]});
        let answer = client.call("session/new", params).await;
        let session = answer["result"]["sessionId"].as_str().unwrap().to_string();

        let id = client.prompt(&session, "who?").await;
        let messages = client
            .read_until(|m| m["method"] == "session/request_permission")
            .await;
        let notice = &updates(&messages, "notice")[0]["description"];
        assert!(notice.as_str().unwrap().contains("`old`"), "{notice}");
        let request = messages.last().unwrap();
        assert_eq!(request["params"]["toolCall"]["title"], "My-Server: who");
        client.choose(request, "allow-once").await;

        let (rest, answer) = client.answer_to(id).await;
        assert_eq!(answer["result"]["stopReason"], "end_turn");
        let done = updates(&rest, "tool_call_update").pop().unwrap();
        assert_eq!(done["rawOutput"], "I am me");
    }

    #[tokio::test]
    async fn gates_ask_and_only_an_offered_approval_runs_the_command() {
        let run = |id: &str| call(id, "bash", json!({ "command": "touch ran" }));
        let mut client =
            Client::start(vec![run("1"), run("2"), run("3"), say("ok"), say("ok")]).await;
        let ran = client.workspace.path().join("ran");
        let session = client.new_session().await;
        let id = client.prompt(&session, "go").await;

        let request = client.permission_request().await;
        assert_eq!(
            request["params"]["toolCall"]["rawInput"]["command"],
            "touch ran"
        );
        client.choose(&request, "made-up").await;
        let request = client.permission_request().await;
        assert!(!ran.exists());

        // The grant covers the third call, so nothing else asks.
        client.choose(&request, "allow-always").await;
        let (messages, answer) = client.answer_to(id).await;
        assert!(messages
            .iter()
            .all(|m| m["method"] != "session/request_permission"));
        assert_eq!(answer["result"]["stopReason"], "end_turn");
        assert!(ran.exists());
    }

    #[tokio::test]
    async fn cancelling_ends_the_turn_and_leaves_the_session_usable() {
        let mut client = Client::start(vec![
            call("1", "bash", json!({ "command": "sleep 60; touch ran" })),
            call("2", "bash", json!({ "command": "touch ran" })),
            say("still here"),
        ])
        .await;
        let session = client.new_session().await;
        let cancel = json!({
            "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session },
        });

        // While a command runs.
        let id = client.prompt(&session, "go").await;
        let request = client.permission_request().await;
        client.choose(&request, "allow-once").await;
        client
            .read_until(|m| m["params"]["update"]["status"] == "in_progress")
            .await;
        let busy = client.prompt(&session, "me too").await;
        assert_eq!(client.answer_to(busy).await.1["error"]["code"], -32600);
        client.send(cancel.clone()).await;
        let (messages, answer) = client.answer_to(id).await;
        assert_eq!(answer["result"]["stopReason"], "cancelled");
        assert_eq!(
            updates(&messages, "tool_call_update").last().unwrap()["status"],
            "failed"
        );

        // While a gate waits.
        let id = client.prompt(&session, "again").await;
        client.permission_request().await;
        client.send(cancel).await;
        let (_, answer) = client.answer_to(id).await;
        assert_eq!(answer["result"]["stopReason"], "cancelled");

        let id = client.prompt(&session, "hello?").await;
        let (_, answer) = client.answer_to(id).await;
        assert_eq!(answer["result"]["stopReason"], "end_turn");
        assert!(!client.workspace.path().join("ran").exists());
    }

    #[tokio::test]
    async fn mistakes_get_the_specified_error_codes() {
        let mut client = Client::start(vec![]).await;
        let session = client.new_session().await;
        let cwd = client.workspace.path().to_path_buf();
        let elsewhere = tempfile::tempdir().unwrap();
        let image = json!([{ "type": "image", "data": "", "mimeType": "image/png" }]);
        for (method, params, code) in [
            ("session/list", json!({}), -32601),
            (
                "session/new",
                json!({ "cwd": "relative", "mcpServers": [] }),
                -32602,
            ),
            (
                "session/load",
                json!({ "sessionId": "nope", "cwd": cwd }),
                -32002,
            ),
            // A session keeps its workspace.
            (
                "session/load",
                json!({ "sessionId": session, "cwd": elsewhere.path() }),
                -32602,
            ),
            (
                "session/prompt",
                json!({ "sessionId": "nope", "prompt": [] }),
                -32002,
            ),
            (
                "session/prompt",
                json!({ "sessionId": session, "prompt": image }),
                -32602,
            ),
            (
                "session/set_config_option",
                json!({ "sessionId": session, "configId": "model", "value": "nope" }),
                -32602,
            ),
        ] {
            let answer = client.call(method, params).await;
            assert_eq!(answer["error"]["code"], code, "{method}: {answer}");
        }

        let params =
            json!({ "sessionId": session, "configId": "reasoning_effort", "value": "high" });
        let answer = client.call("session/set_config_option", params).await;
        assert_eq!(answer["result"]["configOptions"][1]["currentValue"], "high");

        client
            .call("session/close", json!({ "sessionId": session }))
            .await;
        let id = client.prompt(&session, "hi").await;
        assert_eq!(client.answer_to(id).await.1["error"]["code"], -32002);
    }

    #[test]
    fn prompts_keep_mentions_inline_and_append_attachments() {
        let blocks = json!([
            { "type": "text", "text": "Compare " },
            { "type": "resource_link", "uri": "file:///ws/a%20b.rs", "name": "a b.rs" },
            { "type": "text", "text": " with " },
            { "type": "resource", "resource": { "uri": "file:///ws/c.md", "text": "```\nx\n```" } },
        ]);
        assert_eq!(
            prompt_text(blocks.as_array().unwrap()).unwrap(),
            "Compare `/ws/a b.rs` with `/ws/c.md`\n\nContents of `/ws/c.md`:\n````\n```\nx\n```\n````"
        );
    }

    #[test]
    fn unified_diffs_become_one_diff_per_hunk() {
        let diff = "--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n keep\n--- old\n+++ new\n@@ -9 +9 @@\n-x\n\\ No newline at end of file\n+y\n";
        let hunks = diff_contents(Path::new("/ws"), diff);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0]["path"], "/ws/f");
        assert_eq!(hunks[0]["oldText"], "keep\n-- old\n");
        assert_eq!(hunks[0]["newText"], "keep\n++ new\n");
        assert_eq!(hunks[1]["oldText"], "x\n");
        assert_eq!(hunks[1]["newText"], "y\n");
    }
}
