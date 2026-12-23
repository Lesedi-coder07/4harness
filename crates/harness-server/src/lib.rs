//! Headless HTTP + SSE daemon (`4harness serve`) and language-agnostic outbound
//! remote worker task-queue coordinator.
//!
//! Every `/v1` route needs the daemon's bearer token, or for session routes the cookie of a
//! browser that signed in with it: whoever can call them can run the agent and approve its
//! actions. There are no CORS headers, so other web pages cannot use the API.

mod live;
mod login;
mod ui;

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use harness_core::{EngineError, HarnessEngine, SessionGuard, TurnOutcome};
use harness_proto::{
    ReasoningEffort, ToolCall, ToolDefinition, ToolSource, WorkerRegistrationRequest,
    WorkerRegistrationResponse, WorkerTaskAssignment, WorkerTaskCompletion, PROTOCOL_VERSION,
};
use harness_tools::{RawToolOutput, ToolExecutionContext, ToolHandler};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_stream::wrappers::UnboundedReceiverStream;
use uuid::Uuid;

use live::{LiveTurn, LiveTurns, StopOnDrop, TurnEnd};
pub use login::Logins;

#[derive(Clone)]
pub struct ServerState {
    pub engine: Arc<HarnessEngine>,
    pub workers: Arc<WorkerCoordinator>,
    /// Sessions work here or in a directory below it.
    pub default_workspace: PathBuf,
    turns: Arc<LiveTurns>,
    logins: Arc<Logins>,
    controls: Option<Arc<dyn Controls>>,
}

/// What the program that runs the daemon knows about its model endpoint and setup.
#[async_trait]
pub trait Controls: Send + Sync {
    /// Fields to add to `/v1/info`.
    fn info(&self) -> serde_json::Map<String, serde_json::Value>;
    async fn list_models(&self) -> Result<Vec<String>, String>;
    /// Replaces the endpoint's API key until the program ends.
    fn set_key(&self, key: &str) -> Result<(), String>;
}

/// Everything a daemon is made of.
pub struct Daemon {
    pub engine: Arc<HarnessEngine>,
    /// Sessions work here or in a directory below it.
    pub workspace: PathBuf,
    pub token: String,
    /// Keep a clone to make sign-in links without calling the API.
    pub logins: Arc<Logins>,
    pub controls: Option<Arc<dyn Controls>>,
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

pub async fn serve(listener: tokio::net::TcpListener, daemon: Daemon) -> std::io::Result<()> {
    axum::serve(listener, build_router(daemon)).await
}

pub fn build_router(daemon: Daemon) -> Router {
    let default_workspace = std::fs::canonicalize(&daemon.workspace).unwrap_or(daemon.workspace);
    let access = Access {
        token: daemon.token.into(),
        logins: daemon.logins.clone(),
    };
    let state = ServerState {
        engine: daemon.engine,
        workers: Arc::new(WorkerCoordinator::new()),
        default_workspace,
        turns: Arc::default(),
        logins: daemon.logins,
        controls: daemon.controls,
    };

    let token_only = Router::new()
        .route("/v1/login-links", post(create_login_link))
        .route("/v1/workers/register", post(register_worker_handler))
        .route("/v1/workers/:worker_id/tasks", get(stream_worker_tasks))
        .route(
            "/v1/workers/tasks/:task_id/complete",
            post(complete_worker_task),
        )
        .layer(middleware::from_fn_with_state(
            access.clone(),
            require_token,
        ));

    let token_or_browser = Router::new()
        .route("/v1/info", get(info_handler))
        .route("/v1/tools", get(list_tools_handler))
        .route("/v1/models", get(list_models_handler))
        .route("/v1/reasoning-effort", put(set_effort_handler))
        .route("/v1/key", put(set_key_handler))
        .route("/v1/sessions/:session_id/model", put(set_model_handler))
        .route(
            "/v1/sessions/:session_id/approvals",
            get(list_approvals_handler),
        )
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
        .route(
            "/v1/sessions/:session_id/approvals/:approval_id/stream",
            post(stream_approval_handler),
        )
        .route("/v1/sessions/:session_id/stream", get(attach_handler))
        .route("/v1/sessions/:session_id/cancel", post(cancel_handler))
        .route("/v1/logout", post(logout_handler))
        .layer(middleware::from_fn_with_state(
            access,
            require_token_or_browser,
        ));

    Router::new()
        .merge(token_only)
        .merge(token_or_browser)
        .merge(ui::routes())
        .route("/login", get(login_handler))
        .route("/health", get(health_handler))
        .with_state(state)
}

#[derive(Clone)]
struct Access {
    token: Arc<str>,
    logins: Arc<Logins>,
}

impl Access {
    fn has_token(&self, request: &Request) -> bool {
        let presented = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map_or("", |(_, token)| token.trim());
        !self.token.is_empty() && bool::from(presented.as_bytes().ct_eq(self.token.as_bytes()))
    }
}

async fn require_token(State(access): State<Access>, request: Request, next: Next) -> Response {
    if access.has_token(&request) {
        next.run(request).await
    } else {
        ApiError::Unauthorized.into_response()
    }
}

async fn require_token_or_browser(
    State(access): State<Access>,
    request: Request,
    next: Next,
) -> Response {
    if access.has_token(&request) || access.logins.allows(request.method(), request.headers()) {
        next.run(request).await
    } else {
        ApiError::Unauthorized.into_response()
    }
}

async fn create_login_link(State(state): State<ServerState>) -> impl IntoResponse {
    (
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "path": format!("/login?code={}", state.logins.new_link()),
            "expires_in_secs": login::LINK_TTL.as_secs(),
        })),
    )
}

#[derive(Debug, Deserialize)]
struct LoginQuery {
    #[serde(default)]
    code: String,
}

async fn login_handler(
    State(state): State<ServerState>,
    Query(query): Query<LoginQuery>,
    headers: HeaderMap,
) -> Response {
    let no_store = (header::CACHE_CONTROL, "no-store".to_string());
    match state.logins.redeem(&query.code, &headers) {
        Some(cookie) => {
            ([no_store, (header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
        }
        None => (
            StatusCode::FORBIDDEN,
            [no_store],
            "This sign-in link has expired or was already used. Ask for a new one.",
        )
            .into_response(),
    }
}

async fn logout_handler(State(state): State<ServerState>, headers: HeaderMap) -> impl IntoResponse {
    let cookie = state.logins.sign_out(&headers);
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)])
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
    let mut info = json!({
        "protocol": PROTOCOL_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
        "provider": state.engine.provider().provider_name(),
        "default_model": state.engine.provider().default_model(),
        "reasoning_effort": state.engine.reasoning_effort(),
        "sandbox_driver": state.engine.sandbox_driver_name(),
        "workspace": state.default_workspace,
        "registered_tools": tools.len(),
    });
    if let (Some(controls), Some(info)) = (&state.controls, info.as_object_mut()) {
        info.extend(controls.info());
    }
    Json(info)
}

impl ServerState {
    fn controls(&self) -> Result<&Arc<dyn Controls>, ApiError> {
        self.controls
            .as_ref()
            .ok_or_else(|| ApiError::NotFound("this daemon does not offer that setting".into()))
    }
}

async fn list_models_handler(
    State(state): State<ServerState>,
) -> Result<impl IntoResponse, ApiError> {
    let models = state.controls()?.list_models().await;
    Ok(Json(
        json!({ "models": models.map_err(ApiError::Upstream)? }),
    ))
}

#[derive(Debug, Deserialize)]
struct SetKeyRequest {
    key: String,
}

async fn set_key_handler(
    State(state): State<ServerState>,
    Json(req): Json<SetKeyRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let set = state.controls()?.set_key(&req.key);
    set.map_err(ApiError::BadRequest)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct SetEffortRequest {
    /// `null` for the model's default.
    effort: Option<ReasoningEffort>,
}

/// Applies to every session of this daemon.
async fn set_effort_handler(
    State(state): State<ServerState>,
    Json(req): Json<SetEffortRequest>,
) -> impl IntoResponse {
    state.engine.set_reasoning_effort(req.effort);
    StatusCode::NO_CONTENT
}

#[derive(Debug, Deserialize)]
struct SetModelRequest {
    model: String,
}

async fn set_model_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    Json(req): Json<SetModelRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let model = req.model.trim();
    if model.is_empty() {
        return Err(ApiError::BadRequest("`model` must not be empty".into()));
    }
    let _claim = state.engine.claim_session(&session_id).await?;
    let store = state.engine.store();
    store
        .update_session_model(&session_id, model)
        .await
        .map_err(EngineError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

/// What is waiting for a decision, with the arguments exactly as they would run.
async fn list_approvals_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    state.engine.get_session(&session_id).await?;
    let pending = state.engine.store().list_pending_approvals(&session_id);
    let approvals = pending.await.map_err(EngineError::from)?;
    Ok(Json(json!({ "approvals": approvals })))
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
    let running: Vec<&str> = sessions
        .iter()
        .map(|session| session.session_id.as_str())
        .filter(|id| state.turns.get(id).is_some_and(|turn| !turn.is_over()))
        .collect();
    Ok(Json(json!({ "sessions": sessions, "running": running })))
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
    Cancelled {
        session_id: String,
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

/// A turn that was just started, and how it ends.
type Started = (LiveTurn, oneshot::Receiver<TurnEnd>);

impl ServerState {
    /// Claims a session, and returns the length of its log.
    async fn claim(&self, session_id: &str) -> Result<(SessionGuard, u64), ApiError> {
        let guard = self.engine.claim_session(session_id).await?;
        let summary = self.engine.get_session(session_id).await?;
        Ok((guard, summary.event_count))
    }

    async fn start_turn(&self, session_id: &str, prompt: String) -> Result<Started, ApiError> {
        let (guard, events_before) = self.claim(session_id).await?;
        let engine = self.engine.clone();
        let run =
            |guard, tx| async move { engine.run_claimed_turn(guard, &prompt, Some(tx)).await };
        Ok(self
            .turns
            .start(self.engine.clone(), guard, events_before, run))
    }

    async fn start_approval(
        &self,
        session_id: String,
        approval_id: String,
        req: ResolveApprovalRequest,
    ) -> Result<Started, ApiError> {
        let (guard, events_before) = self.claim(&session_id).await?;
        let pending = self
            .engine
            .store()
            .list_pending_approvals(&session_id)
            .await
            .map_err(EngineError::from)?;
        if !pending.iter().any(|p| p.approval_id == approval_id) {
            return Err(ApiError::Engine(EngineError::ApprovalNotFound {
                session_id,
                approval_id,
            }));
        }
        let engine = self.engine.clone();
        let run = |guard, tx| async move {
            engine
                .resolve_claimed_approval(
                    guard,
                    &approval_id,
                    req.approved,
                    &req.approver,
                    req.note,
                    Some(tx),
                )
                .await
        };
        Ok(self
            .turns
            .start(self.engine.clone(), guard, events_before, run))
    }
}

/// Waits for a turn on behalf of its only client. If the client leaves, the turn stops.
async fn finish(
    session_id: String,
    (turn, end): Started,
) -> Result<Json<TurnHttpResponse>, ApiError> {
    let _stop = StopOnDrop(turn);
    match end.await {
        Ok(Some(outcome)) => Ok(Json(outcome?.into())),
        Ok(None) => Ok(Json(TurnHttpResponse::Cancelled { session_id })),
        Err(_) => Err(ApiError::Internal("the turn ended unexpectedly".into())),
    }
}

async fn run_turn_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    Json(req): Json<RunTurnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let started = state.start_turn(&session_id, req.prompt).await?;
    finish(session_id, started).await
}

async fn stream_turn_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    Json(req): Json<RunTurnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (turn, _) = state.start_turn(&session_id, req.prompt).await?;
    Ok(turn.sse())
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
    let started = state
        .start_approval(session_id.clone(), approval_id, req)
        .await?;
    finish(session_id, started).await
}

async fn stream_approval_handler(
    State(state): State<ServerState>,
    Path((session_id, approval_id)): Path<(String, String)>,
    Json(req): Json<ResolveApprovalRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (turn, _) = state.start_approval(session_id, approval_id, req).await?;
    Ok(turn.sse())
}

/// Follows the session's running turn, whoever started it. `204 No Content` means there is
/// nothing to follow, which also stops a browser's `EventSource` from reconnecting.
async fn attach_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    state.engine.get_session(&session_id).await?;
    let last_event_id = headers.get("last-event-id").and_then(|id| id.to_str().ok());
    let stream = state
        .turns
        .get(&session_id)
        .and_then(|turn| turn.resume(last_event_id));
    Ok(match stream {
        Some(sse) => sse.into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// Stops the running turn. Once this answers, the session is free for the next one.
async fn cancel_handler(
    State(state): State<ServerState>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    state.engine.get_session(&session_id).await?;
    let by = if headers.contains_key(header::AUTHORIZATION) {
        "api client"
    } else {
        "browser"
    };
    let cancelled = match state.turns.get(&session_id) {
        Some(turn) if !turn.is_over() => turn.stop_and_wait(by).await,
        _ => false,
    };
    Ok(Json(
        json!({ "session_id": session_id, "cancelled": cancelled }),
    ))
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
    Internal(String),
    /// The model server refused or could not be reached.
    Upstream(String),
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
            ApiError::Upstream(m) => (StatusCode::BAD_GATEWAY, m),
            ApiError::Internal(m) => (StatusCode::INTERNAL_SERVER_ERROR, m),
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_policy::{EnterprisePolicyEngine, SecretRedactor};
    use harness_proto::{SessionEvent, TokenUsage};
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
        start_scripted(workspace, vec![done(); turns]).await
    }

    struct TestControls;

    #[async_trait]
    impl Controls for TestControls {
        fn info(&self) -> serde_json::Map<String, serde_json::Value> {
            [("auto_approve".to_string(), json!(false))]
                .into_iter()
                .collect()
        }
        async fn list_models(&self) -> Result<Vec<String>, String> {
            Err("model server is down".into())
        }
        fn set_key(&self, key: &str) -> Result<(), String> {
            (key == "good").then_some(()).ok_or("bad key".into())
        }
    }

    fn daemon(engine: Arc<HarnessEngine>, workspace: &std::path::Path) -> Daemon {
        Daemon {
            engine,
            workspace: workspace.to_path_buf(),
            token: TOKEN.into(),
            logins: Arc::default(),
            controls: Some(Arc::new(TestControls)),
        }
    }

    fn done() -> ProviderResponse {
        ProviderResponse {
            content: Some("done".into()),
            ..Default::default()
        }
    }

    /// A model reply that asks to run `command`, which needs approval.
    fn bash(command: &str) -> ProviderResponse {
        ProviderResponse {
            tool_calls: vec![ToolCall {
                id: "call_bash".into(),
                name: "bash".into(),
                arguments: json!({ "command": command }).to_string(),
                item_id: None,
                extra: None,
            }],
            ..Default::default()
        }
    }

    async fn start_scripted(
        workspace: &std::path::Path,
        script: Vec<ProviderResponse>,
    ) -> (String, Arc<HarnessEngine>) {
        let engine = Arc::new(HarnessEngine::new(
            Arc::new(SqliteEventStore::in_memory().unwrap()),
            Arc::new(ScriptedMockProvider::new("gpt-4.1", script)),
            Arc::new(EnterprisePolicyEngine::default()),
            Arc::new(SecretRedactor::new()),
            ToolRegistry::with_builtin_defaults(),
            select_sandbox(SandboxMode::Scoped),
            harness_core::EngineConfig::default(),
        ));
        let app = build_router(daemon(engine.clone(), workspace));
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
                (reqwest::Method::POST, "/v1/sessions/s/approvals/a/stream"),
                (reqwest::Method::GET, "/v1/sessions/s/stream"),
                (reqwest::Method::POST, "/v1/sessions/s/cancel"),
                (reqwest::Method::GET, "/v1/models"),
                (reqwest::Method::PUT, "/v1/key"),
                (reqwest::Method::PUT, "/v1/reasoning-effort"),
                (reqwest::Method::PUT, "/v1/sessions/s/model"),
                (reqwest::Method::GET, "/v1/sessions/s/approvals"),
                (reqwest::Method::POST, "/v1/login-links"),
                (reqwest::Method::POST, "/v1/logout"),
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

    /// Runs a turn up to its approval gate and returns the session's URL and the approval's ID.
    async fn paused(base: &str) -> (String, String) {
        let post = |url: String, body: serde_json::Value| async move {
            let response = client().post(url).json(&body).send().await.unwrap();
            response.json::<serde_json::Value>().await.unwrap()
        };
        let created = post(format!("{base}/v1/sessions"), json!({})).await;
        let session = format!(
            "{base}/v1/sessions/{}",
            created["session_id"].as_str().unwrap()
        );
        let turn = post(format!("{session}/turns"), json!({ "prompt": "go" })).await;
        assert_eq!(turn["status"], "awaiting_approval");
        let approval = turn["approval"]["approval_id"].as_str().unwrap();
        (session, approval.to_string())
    }

    fn approve(session: &str, approval: &str) -> reqwest::RequestBuilder {
        client()
            .post(format!("{session}/approvals/{approval}/stream"))
            .json(&json!({ "approved": true, "approver": "me" }))
    }

    /// Reads SSE text until it contains `end`, or to the end of the stream.
    async fn read_until(response: &mut reqwest::Response, end: &str) -> String {
        let mut text = String::new();
        let read = async {
            while !text.contains(end) {
                match response.chunk().await.unwrap() {
                    Some(chunk) => text.push_str(&String::from_utf8_lossy(&chunk)),
                    None => break,
                }
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(10), read).await;
        assert!(done.is_ok(), "timed out waiting for `{end}`");
        text
    }

    const NEVER: &str = "\0";

    #[tokio::test]
    async fn an_approved_turn_streams_its_events() {
        let ws = tempfile::tempdir().unwrap();
        let (base, _) = start_scripted(ws.path(), vec![bash("touch made"), done()]).await;
        let (session, approval) = paused(&base).await;
        let waiting = client().get(format!("{session}/approvals"));
        let waiting: serde_json::Value = waiting.send().await.unwrap().json().await.unwrap();
        assert_eq!(waiting["approvals"][0]["approval_id"], approval);
        assert_eq!(
            approve(&session, "nope").send().await.unwrap().status(),
            404
        );

        let mut stream = approve(&session, &approval).send().await.unwrap();
        assert_eq!(stream.status(), 200);
        let text = read_until(&mut stream, NEVER).await;
        let at = |event: &str| {
            text.find(event)
                .unwrap_or_else(|| panic!("{event}: {text}"))
        };
        assert!(at("tool_execution_started") < at("tool_execution_completed"));
        assert!(at("tool_execution_completed") < at("turn_completed"));
        assert!(ws.path().join("made").exists());
        // An approval is spent once.
        let again = approve(&session, &approval).send().await.unwrap();
        assert_eq!(again.status(), 404);
    }

    #[tokio::test]
    async fn a_turn_can_be_rejoined_and_stopped() {
        let ws = tempfile::tempdir().unwrap();
        let script = vec![bash("sleep 30 && touch late"), done()];
        let (base, engine) = start_scripted(ws.path(), script).await;
        let (session, approval) = paused(&base).await;
        let attach = || client().get(format!("{session}/stream"));
        let cancel = || client().post(format!("{session}/cancel")).send();
        // Paused at a gate, nothing is running.
        assert_eq!(attach().send().await.unwrap().status(), 204);
        let idle: serde_json::Value = cancel().await.unwrap().json().await.unwrap();
        assert_eq!(idle["cancelled"], false);

        // The page that approved goes away, and the turn keeps going.
        let mut first = approve(&session, &approval).send().await.unwrap();
        let text = read_until(&mut first, "tool_execution_started").await;
        let id = text.lines().find_map(|l| l.strip_prefix("id:")).unwrap();
        let id = id.trim().to_string();
        drop(first);

        let mut second = attach().send().await.unwrap();
        let text = read_until(&mut second, "tool_execution_started").await;
        assert!(text.contains("event: attached"), "{text}");
        assert!(text.contains("events_before"), "{text}");

        let started = std::time::Instant::now();
        let stopped: serde_json::Value = cancel().await.unwrap().json().await.unwrap();
        assert_eq!(stopped["cancelled"], true);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(read_until(&mut second, NEVER)
            .await
            .contains("turn_cancelled"));

        // A client that lost its connection gets only what it missed, then nothing.
        let mut late = attach().header("last-event-id", &id).send().await.unwrap();
        let text = read_until(&mut late, NEVER).await;
        assert!(text.contains("turn_cancelled"), "{text}");
        assert!(!text.contains("tool_execution_started"), "{text}");
        let last = text
            .lines()
            .filter_map(|l| l.strip_prefix("id:"))
            .next_back();
        let caught_up = attach().header("last-event-id", last.unwrap().trim());
        assert_eq!(caught_up.send().await.unwrap().status(), 204);
        assert_eq!(attach().send().await.unwrap().status(), 204);

        // The session is free at once, and its log is intact.
        let next = client()
            .post(format!("{session}/turns"))
            .json(&json!({ "prompt": "hi" }));
        let next: serde_json::Value = next.send().await.unwrap().json().await.unwrap();
        assert_eq!(next["status"], "completed");
        let session_id = session.rsplit('/').next().unwrap();
        engine
            .store()
            .verify_session_chain(session_id)
            .await
            .unwrap();
        assert!(!ws.path().join("late").exists());
        let log = engine.store().load_events(session_id).await.unwrap();
        let stops = log.iter().filter(|e| {
            e.event
                == SessionEvent::TurnStopped {
                    stopped_by: "api client".into(),
                }
        });
        assert_eq!(stops.count(), 1);
    }

    #[tokio::test]
    async fn a_waiting_client_hears_of_a_stop_and_stops_the_turn_by_leaving() {
        let ws = tempfile::tempdir().unwrap();
        // Read-only, so it runs without a gate.
        let script = vec![bash("sleep 30"), bash("sleep 30")];
        let (base, engine) = start_scripted(ws.path(), script).await;
        let id = engine.create_session(ws.path(), None, None).await.unwrap();
        let session = format!("{base}/v1/sessions/{id}");
        let wait_for_turn = || {
            let request = client()
                .post(format!("{session}/turns"))
                .json(&json!({ "prompt": "go" }));
            tokio::spawn(async move { request.send().await.unwrap().json().await.unwrap() })
        };
        let running = || async {
            let attach = async {
                loop {
                    let url = format!("{session}/stream");
                    let mut stream = client().get(url).send().await.unwrap();
                    if stream.status() == 200 {
                        read_until(&mut stream, "tool_execution_started").await;
                        break stream;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let attached = tokio::time::timeout(Duration::from_secs(10), attach).await;
            attached.expect("the turn did not start")
        };

        let waiting = wait_for_turn();
        running().await;
        let cancel = client().post(format!("{session}/cancel")).send();
        assert_eq!(cancel.await.unwrap().status(), 200);
        let answer: serde_json::Value = waiting.await.unwrap();
        assert_eq!(answer["status"], "cancelled");

        let waiting: tokio::task::JoinHandle<serde_json::Value> = wait_for_turn();
        let mut watcher = running().await;
        waiting.abort();
        let rest = read_until(&mut watcher, NEVER).await;
        assert!(rest.contains("turn_cancelled"), "{rest}");
    }

    #[tokio::test]
    async fn the_page_is_public_but_locked_down() {
        let ws = tempfile::tempdir().unwrap();
        let (base, _) = start(ws.path(), 0).await;
        for (path, kind) in [
            ("/", "text/html"),
            ("/app.js", "text/javascript"),
            ("/style.css", "text/css"),
        ] {
            let page = reqwest::get(format!("{base}{path}")).await.unwrap();
            assert_eq!(page.status(), 200, "{path}");
            let header = |name: &str| page.headers()[name].to_str().unwrap().to_string();
            assert!(header("content-type").starts_with(kind), "{path}");
            let policy = header("content-security-policy");
            assert!(policy.contains("default-src 'none'") && !policy.contains("unsafe"));
            assert!(policy.contains("frame-ancestors 'none'"));
            assert_eq!(header("x-content-type-options"), "nosniff");
        }
    }

    #[tokio::test]
    async fn settings_can_be_changed_between_turns() {
        let ws = tempfile::tempdir().unwrap();
        let (base, engine) = start(ws.path(), 1).await;
        let id = engine.create_session(ws.path(), None, None).await.unwrap();
        let put = |path: String, body: serde_json::Value| {
            let request = client().put(format!("{base}/v1/{path}")).json(&body);
            async move { request.send().await.unwrap().status().as_u16() }
        };
        let get = |path: &str| {
            let request = client().get(format!("{base}/v1/{path}"));
            async move {
                let response = request.send().await.unwrap();
                (
                    response.status().as_u16(),
                    response.json::<serde_json::Value>().await.unwrap(),
                )
            }
        };
        let model = format!("sessions/{id}/model");
        assert_eq!(put(model.clone(), json!({ "model": "m2" })).await, 204);
        assert_eq!(put(model.clone(), json!({ "model": " " })).await, 400);
        assert_eq!(engine.get_session(&id).await.unwrap().model, "m2");
        let guard = engine.claim_session(&id).await.unwrap();
        assert_eq!(put(model, json!({ "model": "m3" })).await, 409);
        drop(guard);

        let effort = || "reasoning-effort".to_string();
        assert_eq!(put(effort(), json!({ "effort": "high" })).await, 204);
        let (_, info) = get("info").await;
        assert_eq!(info["reasoning_effort"], "high");
        assert_eq!(info["auto_approve"], false);
        assert_eq!(put(effort(), json!({ "effort": null })).await, 204);
        assert_eq!(engine.reasoning_effort(), None);

        assert_eq!(put("key".into(), json!({ "key": "good" })).await, 204);
        assert_eq!(put("key".into(), json!({ "key": "bad" })).await, 400);
        let (status, models) = get("models").await;
        assert_eq!(
            (status, &models["error"]),
            (502, &json!("model server is down"))
        );

        engine.run_turn(&id, "Fix the parser", None).await.unwrap();
        let (_, list) = get("sessions").await;
        assert_eq!(list["sessions"][0]["title"], "Fix the parser");
        assert_eq!(list["running"], json!([]));
    }

    #[tokio::test]
    async fn a_login_link_signs_in_one_browser_on_the_daemons_own_pages() {
        let ws = tempfile::tempdir().unwrap();
        let (base, _) = start(ws.path(), 0).await;
        let browser = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let link = client().post(format!("{base}/v1/login-links"));
        let link: serde_json::Value = link.send().await.unwrap().json().await.unwrap();
        let link = format!("{base}{}", link["path"].as_str().unwrap());

        let wrong = browser.get(format!("{base}/login?code=wrong")).send().await;
        assert_eq!(wrong.unwrap().status(), 403);
        let login = browser.get(&link).send().await.unwrap();
        assert_eq!(login.status(), 303);
        assert_eq!(login.headers()["location"], "/");
        let cookie = login.headers()["set-cookie"].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        assert!(!cookie.contains(TOKEN));
        let again = browser.get(&link).send().await.unwrap();
        assert_eq!(again.status(), 403);
        assert!(!again.headers().contains_key("set-cookie"));

        let cookie = cookie.split(';').next().unwrap().to_string();
        let send = |method: &str, path: &str, headers: &[(&'static str, &str)]| {
            let method = method.parse::<reqwest::Method>().unwrap();
            let mut request = browser
                .request(method, format!("{base}{path}"))
                .header("cookie", format!("other=1; {cookie}"))
                .json(&json!({}));
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            async move { request.send().await.unwrap().status().as_u16() }
        };
        let own = [("sec-fetch-site", "same-origin")];
        // A page from another port on this machine: the browser sends it the cookie anyway.
        let neighbour = [("sec-fetch-site", "same-site")];
        assert_eq!(send("GET", "/v1/sessions", &own).await, 200);
        assert_eq!(send("POST", "/v1/sessions", &own).await, 201);
        assert_eq!(send("GET", "/v1/sessions", &neighbour).await, 401);
        assert_eq!(send("POST", "/v1/sessions", &neighbour).await, 401);
        // Browsers that do not say where a request came from.
        assert_eq!(send("GET", "/v1/sessions", &[]).await, 200);
        assert_eq!(send("POST", "/v1/sessions", &[]).await, 401);
        assert_eq!(
            send("POST", "/v1/sessions", &[("origin", &base)]).await,
            201
        );
        let other = [("origin", "http://127.0.0.1:1")];
        assert_eq!(send("POST", "/v1/sessions", &other).await, 401);
        // A browser cannot sign in others or pose as a worker.
        assert_eq!(send("POST", "/v1/login-links", &own).await, 401);
        assert_eq!(send("POST", "/v1/workers/register", &own).await, 401);

        assert_eq!(send("POST", "/v1/logout", &own).await, 204);
        assert_eq!(send("GET", "/v1/sessions", &own).await, 401);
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

        let app = build_router(daemon(engine, ws.path()));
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
