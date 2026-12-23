//! Headless HTTP + SSE daemon (`4harness serve`) and language-agnostic outbound
//! remote worker task-queue coordinator.
//!
//! Every `/v1` route needs the daemon's bearer token: whoever can call it can run the agent and
//! approve its actions. There are no CORS headers, so web pages cannot use the API.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use harness_core::{EngineError, HarnessEngine, TurnOutcome};
use harness_proto::{
    ToolCall, ToolDefinition, ToolSource, TurnStreamEvent, WorkerRegistrationRequest,
    WorkerRegistrationResponse, WorkerTaskAssignment, WorkerTaskCompletion, PROTOCOL_VERSION,
};
use harness_tools::{RawToolOutput, ToolExecutionContext, ToolHandler};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_stream::wrappers::UnboundedReceiverStream;
use uuid::Uuid;

#[derive(Clone)]
pub struct ServerState {
    pub engine: Arc<HarnessEngine>,
    pub workers: Arc<WorkerCoordinator>,
    /// Sessions work here or in a directory below it.
    pub default_workspace: PathBuf,
}

#[derive(Default)]
pub struct WorkerCoordinator {
    worker_queues: Mutex<HashMap<String, mpsc::UnboundedSender<WorkerTaskAssignment>>>,
    pending_tasks: Mutex<HashMap<String, oneshot::Sender<WorkerTaskCompletion>>>,
    /// Worker names by ID, so a restarted worker can take over its own tools.
    names: Mutex<HashMap<String, String>>,
}

impl WorkerCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn create_worker_queue(
        &self,
    ) -> (String, mpsc::UnboundedReceiver<WorkerTaskAssignment>) {
        let worker_id = format!("wrk_{}", Uuid::new_v4().simple());
        let (tx, rx) = mpsc::unbounded_channel();
        self.worker_queues
            .lock()
            .await
            .insert(worker_id.clone(), tx);
        (worker_id, rx)
    }

    pub async fn take_worker_receiver(
        &self,
        worker_id: &str,
        replacement_tx: mpsc::UnboundedSender<WorkerTaskAssignment>,
    ) -> bool {
        let mut guard = self.worker_queues.lock().await;
        if guard.contains_key(worker_id) {
            guard.insert(worker_id.to_string(), replacement_tx);
            true
        } else {
            false
        }
    }

    pub async fn dispatch_task(
        &self,
        worker_id: &str,
        call: &ToolCall,
        timeout: Duration,
    ) -> Result<WorkerTaskCompletion, String> {
        let tx = {
            let guard = self.worker_queues.lock().await;
            guard.get(worker_id).cloned()
        }
        .ok_or_else(|| format!("remote worker `{worker_id}` is not connected"))?;

        let task_id = format!("tsk_{}", Uuid::new_v4().simple());
        let (done_tx, done_rx) = oneshot::channel();
        self.pending_tasks
            .lock()
            .await
            .insert(task_id.clone(), done_tx);

        let assignment = WorkerTaskAssignment {
            task_id: task_id.clone(),
            session_id: String::new(),
            turn_id: String::new(),
            tool_call: call.clone(),
        };

        if tx.send(assignment).is_err() {
            self.pending_tasks.lock().await.remove(&task_id);
            return Err(format!(
                "remote worker `{worker_id}` disconnected from task stream"
            ));
        }

        match tokio::time::timeout(timeout, done_rx).await {
            Ok(Ok(completion)) => Ok(completion),
            Ok(Err(_)) => Err("worker task completion channel dropped".into()),
            Err(_) => {
                self.pending_tasks.lock().await.remove(&task_id);
                Err(format!(
                    "remote worker `{worker_id}` timed out after {}s executing `{}`",
                    timeout.as_secs(),
                    call.name
                ))
            }
        }
    }

    pub async fn complete_task(
        &self,
        task_id: &str,
        completion: WorkerTaskCompletion,
    ) -> Result<(), String> {
        let sender = self
            .pending_tasks
            .lock()
            .await
            .remove(task_id)
            .ok_or_else(|| format!("unknown or expired task_id `{task_id}`"))?;
        let _ = sender.send(completion);
        Ok(())
    }
}

struct RemoteWorkerToolHandler {
    definition: ToolDefinition,
    worker_id: String,
    coordinator: Arc<WorkerCoordinator>,
}

#[async_trait]
impl ToolHandler for RemoteWorkerToolHandler {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        match self
            .coordinator
            .dispatch_task(&self.worker_id, call, ctx.command_timeout)
            .await
        {
            Ok(done) => {
                if done.is_error {
                    RawToolOutput::err(done.output)
                } else {
                    RawToolOutput::ok(done.output)
                }
            }
            Err(err) => RawToolOutput::err(err),
        }
    }
}

pub async fn serve(
    listener: tokio::net::TcpListener,
    engine: Arc<HarnessEngine>,
    default_workspace: PathBuf,
    token: &str,
) -> std::io::Result<()> {
    let router = build_router(engine, default_workspace, token);
    axum::serve(listener, router).await
}

pub fn build_router(engine: Arc<HarnessEngine>, default_workspace: PathBuf, token: &str) -> Router {
    let default_workspace = std::fs::canonicalize(&default_workspace).unwrap_or(default_workspace);
    let token: Arc<str> = token.into();
    let state = ServerState {
        engine,
        workers: Arc::new(WorkerCoordinator::new()),
        default_workspace,
    };

    Router::new()
        .route("/v1/info", get(info_handler))
        .route("/v1/tools", get(list_tools_handler))
        .route(
            "/v1/sessions",
            post(create_session_handler).get(list_sessions_handler),
        )
        .route("/v1/sessions/:session_id", get(get_session_handler))
        .route("/v1/sessions/:session_id/events", get(list_events_handler))
        .route(
            "/v1/sessions/:session_id/verify",
            get(verify_session_handler),
        )
        .route("/v1/sessions/:session_id/turns", post(run_turn_handler))
        .route(
            "/v1/sessions/:session_id/turns/stream",
            post(stream_turn_handler),
        )
        .route(
            "/v1/sessions/:session_id/approvals/:approval_id",
            post(resolve_approval_handler),
        )
        .route("/v1/workers/register", post(register_worker_handler))
        .route("/v1/workers/:worker_id/tasks", get(stream_worker_tasks))
        .route(
            "/v1/workers/tasks/:task_id/complete",
            post(complete_worker_task),
        )
        .layer(middleware::from_fn_with_state(token, require_token))
        .route("/health", get(health_handler))
        .with_state(state)
}

async fn require_token(State(token): State<Arc<str>>, request: Request, next: Next) -> Response {
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map_or("", |(_, token)| token.trim());
    if !token.is_empty() && bool::from(presented.as_bytes().ct_eq(token.as_bytes())) {
        next.run(request).await
    } else {
        ApiError::Unauthorized.into_response()
    }
}

/// Open to anyone, for load balancers. Details are in `/v1/info`.
async fn health_handler() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "protocol": PROTOCOL_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn info_handler(State(state): State<ServerState>) -> impl IntoResponse {
    let tools = state.engine.tool_definitions().await;
    Json(json!({
        "protocol": PROTOCOL_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
        "provider": state.engine.provider().provider_name(),
        "default_model": state.engine.provider().default_model(),
        "sandbox_driver": state.engine.sandbox_driver_name(),
        "registered_tools": tools.len(),
    }))
}

async fn list_tools_handler(State(state): State<ServerState>) -> impl IntoResponse {
    let tools = state.engine.tool_definitions().await;
    Json(json!({ "tools": tools }))
}

#[derive(Debug, Default, Deserialize)]
struct CreateSessionRequest {
    workspace_root: Option<String>,
    model: Option<String>,
    system_prompt: Option<String>,
}

async fn create_session_handler(
    State(state): State<ServerState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let ws = req
        .workspace_root
        .map(PathBuf::from)
        .unwrap_or_else(|| state.default_workspace.clone());
    let allowed =
        std::fs::canonicalize(&ws).is_ok_and(|path| path.starts_with(&state.default_workspace));
    if !allowed {
        return Err(ApiError::Forbidden(format!(
            "`workspace_root` must be an existing directory inside `{}`",
            state.default_workspace.display()
        )));
    }

    let session_id = state
        .engine
        .create_session(&ws, req.model.as_deref(), req.system_prompt.as_deref())
        .await?;
    let summary = state.engine.get_session(&session_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "session_id": session_id,
            "session": summary,
        })),
    ))
}

async fn list_sessions_handler(
    State(state): State<ServerState>,
) -> Result<impl IntoResponse, ApiError> {
    let sessions = state
        .engine
        .store()
        .list_sessions(50)
        .await
        .map_err(EngineError::from)?;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn get_session_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let summary = state.engine.get_session(&session_id).await?;
    Ok(Json(summary))
}

async fn list_events_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let events = state
        .engine
        .store()
        .load_events(&session_id)
        .await
        .map_err(EngineError::from)?;
    Ok(Json(json!({ "session_id": session_id, "events": events })))
}

async fn verify_session_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let count = state
        .engine
        .store()
        .verify_session_chain(&session_id)
        .await
        .map_err(EngineError::from)?;
    Ok(Json(json!({
        "session_id": session_id,
        "verified": true,
        "event_count": count,
    })))
}

#[derive(Debug, Deserialize)]
struct RunTurnRequest {
    prompt: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // Built once per turn, so size is irrelevant.
enum TurnHttpResponse {
    Completed {
        session_id: String,
        turn_id: String,
        final_text: String,
        steps: usize,
        usage: harness_proto::TokenUsage,
    },
    AwaitingApproval {
        session_id: String,
        turn_id: String,
        approval: harness_proto::ApprovalRequest,
        usage: harness_proto::TokenUsage,
    },
}

impl From<TurnOutcome> for TurnHttpResponse {
    fn from(outcome: TurnOutcome) -> Self {
        match outcome {
            TurnOutcome::Completed {
                session_id,
                turn_id,
                final_text,
                steps,
                usage,
            } => Self::Completed {
                session_id,
                turn_id,
                final_text,
                steps,
                usage,
            },
            TurnOutcome::PausedForApproval {
                session_id,
                turn_id,
                approval,
                usage,
            } => Self::AwaitingApproval {
                session_id,
                turn_id,
                approval,
                usage,
            },
        }
    }
}

async fn run_turn_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    Json(req): Json<RunTurnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let outcome = state
        .engine
        .run_turn(&session_id, &req.prompt, None)
        .await?;
    Ok(Json(TurnHttpResponse::from(outcome)))
}

async fn stream_turn_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    Json(req): Json<RunTurnRequest>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let guard = state.engine.claim_session(&session_id).await?;
    let (tx, rx) = mpsc::unbounded_channel::<TurnStreamEvent>();
    let engine = state.engine.clone();

    tokio::spawn(async move {
        if let Err(err) = engine
            .run_claimed_turn(guard, &req.prompt, Some(tx.clone()))
            .await
        {
            let _ = tx.send(TurnStreamEvent::Error {
                message: err.to_string(),
            });
        }
    });

    let stream = UnboundedReceiverStream::new(rx).map(|ev| {
        let json_str = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
        Ok(Event::default().data(json_str))
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Debug, Deserialize)]
struct ResolveApprovalRequest {
    approved: bool,
    approver: String,
    #[serde(default)]
    note: Option<String>,
}

async fn resolve_approval_handler(
    State(state): State<ServerState>,
    Path((session_id, approval_id)): Path<(String, String)>,
    Json(req): Json<ResolveApprovalRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let outcome = state
        .engine
        .resolve_approval(
            &session_id,
            &approval_id,
            req.approved,
            &req.approver,
            req.note,
            None,
        )
        .await?;
    Ok(Json(TurnHttpResponse::from(outcome)))
}

// ---------------------------------------------------------------------------
// Outbound Remote Worker Endpoints (Language-Agnostic HTTP + SSE)
// ---------------------------------------------------------------------------

async fn register_worker_handler(
    State(state): State<ServerState>,
    Json(req): Json<WorkerRegistrationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (worker_id, _initial_rx) = state.workers.create_worker_queue().await;
    let mut registered_tools = Vec::with_capacity(req.tools.len());
    let mut handlers: Vec<Arc<dyn ToolHandler>> = Vec::with_capacity(req.tools.len());

    for mut tool in req.tools {
        tool.source = ToolSource::RemoteWorker {
            worker_id: worker_id.clone(),
        };
        registered_tools.push(tool.name.clone());
        handlers.push(Arc::new(RemoteWorkerToolHandler {
            definition: tool,
            worker_id: worker_id.clone(),
            coordinator: state.workers.clone(),
        }));
    }

    // Held until the tools are in place, so registrations cannot interleave.
    let mut names = state.workers.names.lock().await;
    let same_worker = |tool: &ToolDefinition| match &tool.source {
        ToolSource::RemoteWorker { worker_id } => names.get(worker_id) == Some(&req.worker_name),
        _ => false,
    };
    if let Err(name) = state.engine.replace_tools(handlers, same_worker).await {
        state.workers.worker_queues.lock().await.remove(&worker_id);
        return Err(ApiError::Conflict(format!(
            "a tool named `{name}` already exists; choose another name"
        )));
    }
    let mut queues = state.workers.worker_queues.lock().await;
    names.retain(|id, name| {
        let replaced = *name == req.worker_name;
        if replaced {
            queues.remove(id);
        }
        !replaced
    });
    names.insert(worker_id.clone(), req.worker_name.clone());
    drop((names, queues));

    tracing::info!(
        worker_id = %worker_id,
        worker_name = %req.worker_name,
        tools = ?registered_tools,
        "registered outbound remote worker"
    );

    Ok((
        StatusCode::CREATED,
        Json(WorkerRegistrationResponse {
            worker_id,
            registered_tools,
        }),
    ))
}

async fn stream_worker_tasks(
    State(state): State<ServerState>,
    Path(worker_id): Path<String>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let (tx, rx) = mpsc::unbounded_channel::<WorkerTaskAssignment>();
    let exists = state.workers.take_worker_receiver(&worker_id, tx).await;
    if !exists {
        return Err(ApiError::NotFound(format!(
            "worker `{worker_id}` is not registered"
        )));
    }

    let stream = UnboundedReceiverStream::new(rx).map(|task| {
        let payload = serde_json::to_string(&task).unwrap_or_else(|_| "{}".into());
        Ok(Event::default().event("task").data(payload))
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn complete_worker_task(
    State(state): State<ServerState>,
    Path(task_id): Path<String>,
    Json(completion): Json<WorkerTaskCompletion>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .workers
        .complete_task(&task_id, completion)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug)]
enum ApiError {
    Engine(EngineError),
    Unauthorized,
    Forbidden(String),
    Conflict(String),
    NotFound(String),
    BadRequest(String),
}

impl From<EngineError> for ApiError {
    fn from(err: EngineError) -> Self {
        Self::Engine(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, msg) = match self {
            ApiError::Engine(EngineError::Storage(
                harness_storage::StorageError::SessionNotFound(s),
            )) => (StatusCode::NOT_FOUND, format!("session `{s}` not found")),
            ApiError::Engine(EngineError::ApprovalNotFound {
                session_id,
                approval_id,
            }) => (
                StatusCode::NOT_FOUND,
                format!("approval `{approval_id}` not found on session `{session_id}`"),
            ),
            ApiError::Engine(err @ EngineError::SessionBusy(_)) => {
                (StatusCode::CONFLICT, err.to_string())
            }
            ApiError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "send the daemon's token as `Authorization: Bearer <token>`".into(),
            ),
            ApiError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
            ApiError::Conflict(m) => (StatusCode::CONFLICT, m),
            ApiError::Engine(other) => (StatusCode::BAD_GATEWAY, other.to_string()),
            ApiError::NotFound(m) => (StatusCode::NOT_FOUND, m),
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_policy::{EnterprisePolicyEngine, SecretRedactor};
    use harness_proto::TokenUsage;
    use harness_providers::{ProviderResponse, ScriptedMockProvider};
    use harness_sandbox::{select_sandbox, SandboxMode};
    use harness_storage::SqliteEventStore;
    use harness_tools::ToolRegistry;

    const TOKEN: &str = "test-token";

    fn client() -> reqwest::Client {
        let mut headers = reqwest::header::HeaderMap::new();
        let value = format!("Bearer {TOKEN}").parse().unwrap();
        headers.insert(reqwest::header::AUTHORIZATION, value);
        reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .unwrap()
    }

    /// Starts a daemon whose model answers "done" `turns` times.
    async fn start(workspace: &std::path::Path, turns: usize) -> (String, Arc<HarnessEngine>) {
        let done = ProviderResponse {
            content: Some("done".into()),
            ..Default::default()
        };
        let engine = Arc::new(HarnessEngine::new(
            Arc::new(SqliteEventStore::in_memory().unwrap()),
            Arc::new(ScriptedMockProvider::new("gpt-4.1", vec![done; turns])),
            Arc::new(EnterprisePolicyEngine::default()),
            Arc::new(SecretRedactor::new()),
            ToolRegistry::with_builtin_defaults(),
            select_sandbox(SandboxMode::Scoped),
            harness_core::EngineConfig::default(),
        ));
        let app = build_router(engine.clone(), workspace.to_path_buf(), TOKEN);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, engine)
    }

    #[tokio::test]
    async fn the_api_needs_the_token_and_is_closed_to_web_pages() {
        let ws = tempfile::tempdir().unwrap();
        let (base, engine) = start(ws.path(), 0).await;
        let anyone = reqwest::Client::new();
        for auth in [None, Some("Bearer wrong"), Some("Bearer "), Some(TOKEN)] {
            for (method, path) in [
                (reqwest::Method::POST, "/v1/sessions"),
                (reqwest::Method::GET, "/v1/tools"),
                (reqwest::Method::GET, "/v1/info"),
                (reqwest::Method::POST, "/v1/sessions/s/turns"),
                (reqwest::Method::POST, "/v1/sessions/s/turns/stream"),
                (reqwest::Method::POST, "/v1/sessions/s/approvals/a"),
                (reqwest::Method::POST, "/v1/workers/register"),
                (reqwest::Method::GET, "/v1/workers/w/tasks"),
                (reqwest::Method::POST, "/v1/workers/tasks/t/complete"),
            ] {
                let mut request = anyone.request(method, format!("{base}{path}"));
                if let Some(auth) = auth {
                    request = request.header("authorization", auth);
                }
                assert_eq!(request.send().await.unwrap().status(), 401, "{path}");
            }
        }
        assert!(engine.store().list_sessions(1).await.unwrap().is_empty());

        let health = anyone.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), 200);

        let preflight = anyone
            .request(reqwest::Method::OPTIONS, format!("{base}/v1/sessions"))
            .header("origin", "https://evil.example")
            .header("access-control-request-method", "POST")
            .send()
            .await
            .unwrap();
        assert!(!preflight
            .headers()
            .contains_key("access-control-allow-origin"));
    }

    #[tokio::test]
    async fn sessions_stay_inside_the_served_workspace() {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(ws.path().join("repo")).unwrap();
        let (base, _) = start(ws.path(), 0).await;
        for (root, expected) in [
            (ws.path().join("repo"), 201),
            (outside.path().to_path_buf(), 403),
            (ws.path().join("repo/../.."), 403),
            (ws.path().join("missing"), 403),
        ] {
            let request = client()
                .post(format!("{base}/v1/sessions"))
                .json(&json!({ "workspace_root": root }));
            assert_eq!(request.send().await.unwrap().status(), expected, "{root:?}");
        }
    }

    #[tokio::test]
    async fn a_busy_session_refuses_another_turn() {
        let ws = tempfile::tempdir().unwrap();
        let (base, engine) = start(ws.path(), 1).await;
        let session = engine.create_session(ws.path(), None, None).await.unwrap();
        let guard = engine.claim_session(&session).await.unwrap();
        let send = |path: &str| {
            client()
                .post(format!("{base}/v1/sessions/{session}/{path}"))
                .json(&json!({ "prompt": "hi" }))
                .send()
        };
        assert_eq!(send("turns").await.unwrap().status(), 409);
        assert_eq!(send("turns/stream").await.unwrap().status(), 409);
        drop(guard);
        assert_eq!(send("turns").await.unwrap().status(), 200);
    }

    #[tokio::test]
    async fn workers_cannot_shadow_tools_but_can_reconnect() {
        let ws = tempfile::tempdir().unwrap();
        let (base, engine) = start(ws.path(), 0).await;
        let register = |worker: &str, tools: &[&str]| {
            let tools = tools.iter().map(|name| ToolDefinition {
                name: name.to_string(),
                description: "remote".into(),
                parameters: json!({}),
                source: ToolSource::NativeRust,
            });
            client()
                .post(format!("{base}/v1/workers/register"))
                .json(&WorkerRegistrationRequest {
                    worker_name: worker.into(),
                    tools: tools.collect(),
                })
                .send()
        };
        assert_eq!(register("a", &["x", "bash"]).await.unwrap().status(), 409);
        assert_eq!(register("a", &["x", "x"]).await.unwrap().status(), 409);
        assert_eq!(register("a", &["x", "y"]).await.unwrap().status(), 201);
        assert_eq!(register("b", &["x"]).await.unwrap().status(), 409);
        // The same worker, restarted with a different set of tools.
        assert_eq!(register("a", &["x", "z"]).await.unwrap().status(), 201);
        let tools = engine.tool_definitions().await;
        let has = |name: &str| tools.iter().any(|t| t.name == name);
        assert!(has("x") && has("z") && !has("y"));
        let bash = tools.iter().find(|t| t.name == "bash").unwrap();
        assert_eq!(bash.source, ToolSource::NativeRust);
    }

    #[tokio::test]
    async fn server_executes_outbound_worker_tool_end_to_end() {
        let ws = tempfile::tempdir().unwrap();
        let provider = Arc::new(ScriptedMockProvider::new(
            "gpt-4.1",
            vec![
                ProviderResponse {
                    content: None,
                    tool_calls: vec![ToolCall {
                        id: "call_ts_1".into(),
                        name: "lookup_customer_tier".into(),
                        arguments: json!({ "org_id": "acme_enterprise" }).to_string(),
                        item_id: None,
                        extra: None,
                    }],
                    reasoning_items: vec![],
                    usage: TokenUsage::default(),
                },
                ProviderResponse {
                    content: Some("Customer acme_enterprise is on the Platinum VPC tier.".into()),
                    tool_calls: vec![],
                    reasoning_items: vec![],
                    usage: TokenUsage::default(),
                },
            ],
        ));

        let store = Arc::new(SqliteEventStore::in_memory().unwrap());
        let engine = Arc::new(HarnessEngine::new(
            store,
            provider,
            Arc::new(EnterprisePolicyEngine::default()),
            Arc::new(SecretRedactor::new()),
            ToolRegistry::with_builtin_defaults(),
            select_sandbox(SandboxMode::Scoped),
            harness_core::EngineConfig::default(),
        ));

        let app = build_router(engine, ws.path().to_path_buf(), TOKEN);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let base = format!("http://{addr}");
        let http = client();

        // 1. Register outbound worker tool
        let reg_resp: WorkerRegistrationResponse = http
            .post(format!("{base}/v1/workers/register"))
            .json(&WorkerRegistrationRequest {
                worker_name: "remote-test-worker".into(),
                tools: vec![ToolDefinition {
                    name: "lookup_customer_tier".into(),
                    description: "Look up enterprise tier".into(),
                    parameters: json!({
                        "type": "object",
                        "properties": { "org_id": { "type": "string" } },
                        "required": ["org_id"]
                    }),
                    source: ToolSource::NativeRust,
                }],
            })
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        // 2. Spawn simulated worker listening to SSE task stream
        let worker_id = reg_resp.worker_id.clone();
        let base_clone = base.clone();
        let http_clone = http.clone();
        tokio::spawn(async move {
            let mut resp = http_clone
                .get(format!("{base_clone}/v1/workers/{worker_id}/tasks"))
                .send()
                .await
                .unwrap()
                .bytes_stream();

            let mut buf = String::new();
            while let Some(Ok(chunk)) = resp.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(idx) = buf.find("\n\n") {
                    let block = buf[..idx].to_string();
                    buf = buf[idx + 2..].to_string();
                    for line in block.lines() {
                        if let Some(data) = line.strip_prefix("data:") {
                            let assignment: WorkerTaskAssignment =
                                serde_json::from_str(data.trim()).unwrap();
                            http_clone
                                .post(format!(
                                    "{base_clone}/v1/workers/tasks/{}/complete",
                                    assignment.task_id
                                ))
                                .json(&WorkerTaskCompletion {
                                    worker_id: worker_id.clone(),
                                    output: r#"{"tier":"Platinum VPC"}"#.into(),
                                    is_error: false,
                                })
                                .send()
                                .await
                                .unwrap();
                        }
                    }
                }
            }
        });

        // Give SSE stream a brief moment to connect
        tokio::time::sleep(Duration::from_millis(50)).await;

        // 3. Create session & run turn invoking the worker tool
        let create_val: serde_json::Value = http
            .post(format!("{base}/v1/sessions"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let session_id = create_val["session_id"].as_str().unwrap();

        let turn_val: serde_json::Value = http
            .post(format!("{base}/v1/sessions/{session_id}/turns"))
            .json(&json!({ "prompt": "What tier is acme_enterprise on?" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert_eq!(turn_val["status"], "completed");
        assert!(turn_val["final_text"]
            .as_str()
            .unwrap()
            .contains("Platinum VPC"));
    }
}
