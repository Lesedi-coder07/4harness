//! Headless HTTP + SSE daemon (`4harness serve`) and language-agnostic outbound
//! remote worker task-queue coordinator.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::StatusCode;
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
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

#[derive(Clone)]
pub struct ServerState {
    pub engine: Arc<HarnessEngine>,
    pub workers: Arc<WorkerCoordinator>,
    pub default_workspace: PathBuf,
}

#[derive(Default)]
pub struct WorkerCoordinator {
    worker_queues: Mutex<HashMap<String, mpsc::UnboundedSender<WorkerTaskAssignment>>>,
    pending_tasks: Mutex<HashMap<String, oneshot::Sender<WorkerTaskCompletion>>>,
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
) -> std::io::Result<()> {
    let router = build_router(engine, default_workspace);
    axum::serve(listener, router).await
}

pub fn build_router(engine: Arc<HarnessEngine>, default_workspace: PathBuf) -> Router {
    let state = ServerState {
        engine,
        workers: Arc::new(WorkerCoordinator::new()),
        default_workspace,
    };

    Router::new()
        .route("/health", get(health_handler))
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
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health_handler(State(state): State<ServerState>) -> impl IntoResponse {
    let tools = state.engine.tool_definitions().await;
    Json(json!({
        "status": "ok",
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
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::unbounded_channel::<TurnStreamEvent>();
    let engine = state.engine.clone();

    tokio::spawn(async move {
        if let Err(err) = engine
            .run_turn(&session_id, &req.prompt, Some(tx.clone()))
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

    Sse::new(stream).keep_alive(KeepAlive::default())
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
) -> impl IntoResponse {
    let (worker_id, _initial_rx) = state.workers.create_worker_queue().await;
    let mut registered_tools = Vec::with_capacity(req.tools.len());

    for mut tool in req.tools {
        tool.source = ToolSource::RemoteWorker {
            worker_id: worker_id.clone(),
        };
        registered_tools.push(tool.name.clone());
        let handler = Arc::new(RemoteWorkerToolHandler {
            definition: tool,
            worker_id: worker_id.clone(),
            coordinator: state.workers.clone(),
        });
        state.engine.register_tool(handler).await;
    }

    tracing::info!(
        worker_id = %worker_id,
        worker_name = %req.worker_name,
        tools = ?registered_tools,
        "registered outbound remote worker"
    );

    (
        StatusCode::CREATED,
        Json(WorkerRegistrationResponse {
            worker_id,
            registered_tools,
        }),
    )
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

        let app = build_router(engine, ws.path().to_path_buf());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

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
