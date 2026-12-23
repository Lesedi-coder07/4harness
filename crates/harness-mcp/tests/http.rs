//! Streamable HTTP servers on the current protocol revision, with credentials.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderName, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Router;
use harness_mcp::{connect, FixedHeaders, ServerConfig, Transport};
use harness_policy::NetworkAccess;
use harness_proto::ToolCall;
use harness_providers::{
    AuthStrategy, NoAuth, ProviderError, RefreshingBearerAuth, TokenRefresher,
};
use harness_sandbox::{select_sandbox, SandboxMode};
use harness_tools::ToolExecutionContext;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use rmcp::ServerHandler;
use serde_json::json;

struct Echo;

impl ServerHandler for Echo {
    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let schema = json!({ "type": "object", "properties": { "text": { "type": "string" } } });
        let schema = schema.as_object().unwrap().clone();
        Ok(ListToolsResult::with_all_items(vec![Tool::new(
            "echo", "Repeats", schema,
        )]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let version = context.protocol_version().unwrap();
        let text = request.arguments.unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string();
        let content = vec![ContentBlock::text(format!("{text} over {version}"))];
        Ok(CallToolResponse::Complete(CallToolResult::success(content)))
    }
}

/// Serves `/mcp` to requests that `accept` lets through, and redirects to it from `/moved`.
async fn serve(accept: impl Fn(&HeaderMap) -> bool + Clone + Send + Sync + 'static) -> String {
    let service: StreamableHttpService<Echo, LocalSessionManager> =
        StreamableHttpService::new(|| Ok(Echo), Default::default(), Default::default());
    let check = move |request: Request, next: Next| {
        let accept = accept.clone();
        async move {
            if accept(request.headers()) {
                next.run(request).await
            } else {
                let challenge = [(header::WWW_AUTHENTICATE, "Bearer")];
                Response::into_response((StatusCode::UNAUTHORIZED, challenge).into_response())
            }
        }
    };
    let moved = || async { Redirect::temporary("/mcp") };
    let app = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn(check))
        .route("/moved", axum::routing::any(moved));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

fn config(url: String, headers: FixedHeaders, auth: Arc<dyn AuthStrategy>) -> ServerConfig {
    ServerConfig {
        name: "web".into(),
        transport: Transport::Http { url, headers, auth },
        tools: None,
        startup_timeout: Duration::from_secs(20),
        tool_timeout: Duration::from_secs(20),
    }
}

async fn echo(config: ServerConfig) -> String {
    let tools = connect(config).await.unwrap();
    assert_eq!(tools[0].definition().name, "mcp__web__echo");
    let ctx = ToolExecutionContext {
        workspace_root: std::env::temp_dir(),
        sandbox: select_sandbox(SandboxMode::Scoped),
        command_timeout: Duration::from_secs(5),
        bash_network: NetworkAccess::Deny,
    };
    let call = ToolCall {
        id: "1".into(),
        name: "mcp__web__echo".into(),
        arguments: json!({ "text": "hi" }).to_string(),
        item_id: None,
        extra: None,
    };
    let result = tools[0].execute(&call, &ctx).await;
    assert!(!result.is_error, "{}", result.output);
    result.output
}

#[tokio::test]
async fn sends_fixed_headers_and_follows_redirects_on_the_same_server() {
    let url = serve(|headers| headers.get("x-key").is_some_and(|v| v == "k")).await;
    let headers = FixedHeaders::new([("X-Key".to_string(), "k".to_string())]).unwrap();
    let config = config(format!("{url}/moved"), headers, Arc::new(NoAuth));
    assert_eq!(echo(config).await, "hi over 2026-07-28");
}

/// Prints `token-1`, `token-2`, and so on.
struct Counter(AtomicUsize);

#[async_trait]
impl TokenRefresher for Counter {
    async fn fetch_token(&self) -> Result<(String, Duration), ProviderError> {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Ok((format!("token-{n}"), Duration::from_secs(3600)))
    }
}

#[tokio::test]
async fn renews_a_token_that_the_server_rejects() {
    // Each token works for two requests.
    let uses = Arc::new(AtomicUsize::new(0));
    let url = serve(move |headers| {
        let token = headers[&HeaderName::from_static("authorization")]
            .to_str()
            .unwrap();
        let current = uses.load(Ordering::SeqCst) / 2 + 1;
        let valid = token == format!("Bearer token-{current}");
        uses.fetch_add(usize::from(valid), Ordering::SeqCst);
        valid
    })
    .await;
    let auth = RefreshingBearerAuth::new(Arc::new(Counter(AtomicUsize::new(0))));
    let config = config(
        format!("{url}/mcp"),
        FixedHeaders::default(),
        Arc::new(auth),
    );
    assert_eq!(echo(config).await, "hi over 2026-07-28");
}

#[tokio::test]
async fn failures_say_what_to_do_and_hide_keys_in_the_url() {
    let url = serve(|_| false).await;
    let refused = config(
        format!("{url}/mcp"),
        FixedHeaders::default(),
        Arc::new(NoAuth),
    );
    let err = connect(refused).await.err().unwrap();
    assert!(err.contains("credentials"), "{err}");

    // Nothing listens on this port any more.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let gone = format!("http://127.0.0.1:{port}/mcp?key=hunter2");
    let gone = config(gone, FixedHeaders::default(), Arc::new(NoAuth));
    let err = connect(gone).await.err().unwrap();
    assert!(!err.contains("hunter2"), "{err}");
    assert!(err.contains("refused"), "{err}");
}
