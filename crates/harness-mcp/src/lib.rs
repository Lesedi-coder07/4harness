//! Model Context Protocol (MCP) client.
//!
//! Connects to the operator's MCP servers, over stdio or Streamable HTTP, and offers their tools
//! to the agent. The official SDK handles the protocol, including servers that predate the
//! 2026-07-28 revision. Resources, prompts, and requests from servers are not supported.
//! Specification: <https://modelcontextprotocol.io/specification/2026-07-28>

mod http;
mod stdio;

use std::collections::HashSet;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use harness_proto::{ToolCall, ToolDefinition, ToolSource, MCP_TOOL_PREFIX};
use harness_providers::AuthStrategy;
use harness_tools::{clip_middle, RawToolOutput, ToolExecutionContext, ToolHandler};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, ContentBlock,
    Implementation, ProtocolVersion, ResourceContents, Tool,
};
use rmcp::service::{
    ClientInitializeError, ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService,
    ServiceError,
};
use rmcp::transport::streamable_http_client::StreamableHttpError;
use rmcp::transport::DynamicTransportError;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

pub use http::FixedHeaders;
pub use stdio::Command;

/// OpenAI's limit for a function name.
const MAX_TOOL_NAME: usize = 64;
const MAX_SERVER_NAME: usize = 32;
const MAX_OUTPUT_CHARS: usize = 32_000;

pub struct ServerConfig {
    /// Must pass [`valid_server_name`].
    pub name: String,
    pub transport: Transport,
    /// Offers only these tools, by the server's own names. `None` offers all of them.
    pub tools: Option<Vec<String>>,
    /// Limit for starting the server and listing its tools.
    pub startup_timeout: Duration,
    pub tool_timeout: Duration,
}

pub enum Transport {
    /// A program that speaks MCP on stdin and stdout.
    Stdio(Command),
    /// A Streamable HTTP endpoint.
    Http {
        url: String,
        headers: FixedHeaders,
        auth: Arc<dyn AuthStrategy>,
    },
}

/// Letters, digits, `-`, and single `_` inside the name, so that a tool's full name says which
/// server it is from.
pub fn valid_server_name(name: &str) -> bool {
    (1..=MAX_SERVER_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !name.contains("__")
        && !name.starts_with('_')
        && !name.ends_with('_')
}

/// The name the model sees for a server's tool. Names that model APIs would refuse are changed,
/// and get a hash so that they stay distinct.
pub fn full_tool_name(server: &str, tool: &str) -> String {
    let clean: String = tool
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
            _ => '_',
        })
        .collect();
    let mut name = format!("{MCP_TOOL_PREFIX}{server}__{clean}");
    if clean != tool || name.len() > MAX_TOOL_NAME {
        let hash = hex::encode(&Sha256::digest(tool)[..4]);
        name.truncate(MAX_TOOL_NAME - hash.len() - 1);
        name = format!("{name}_{hash}");
    }
    name
}

/// Connects to a server and returns its tools, which keep the connection open. The error is for
/// the operator to read.
pub async fn connect(config: ServerConfig) -> Result<Vec<Arc<dyn ToolHandler>>, String> {
    let (connection, tools) = Connection::open(&config).await?;
    let server = Arc::new(Server {
        config,
        connection: Mutex::new(Some(Arc::new(connection))),
    });
    let mut seen = HashSet::new();
    let mut handlers: Vec<Arc<dyn ToolHandler>> = Vec::new();
    for tool in tools {
        let wanted = server.config.tools.as_ref();
        if wanted.is_some_and(|names| !names.iter().any(|name| *name == tool.name)) {
            continue;
        }
        if seen.insert(tool.name.clone()) {
            handlers.push(Arc::new(McpTool {
                definition: define(&server.config.name, &tool),
                tool: tool.name.into_owned(),
                server: server.clone(),
            }));
        }
    }
    for name in server.config.tools.iter().flatten() {
        if !seen.contains(name.as_str()) {
            tracing::warn!("MCP server `{}` has no tool `{name}`", server.config.name);
        }
    }
    Ok(handlers)
}

fn define(server: &str, tool: &Tool) -> ToolDefinition {
    let text = tool.description.as_deref().or(tool.title.as_deref());
    ToolDefinition {
        name: full_tool_name(server, &tool.name),
        description: printable(text.unwrap_or_default()),
        parameters: parameters(&tool.input_schema),
        source: ToolSource::Mcp {
            server: server.to_string(),
        },
    }
}

/// Text from a server without the control characters that could disturb the operator's terminal.
fn printable(text: &str) -> String {
    text.trim()
        .replace(|c: char| c.is_control() && c != '\n' && c != '\t', "")
}

/// Model APIs refuse the whole request if one tool's schema is not a plain object at the top
/// level. The server still checks the arguments against its own schema.
fn parameters(schema: &Map<String, Value>) -> Value {
    let mut schema = schema.clone();
    for key in ["anyOf", "oneOf", "allOf", "not", "enum"] {
        schema.remove(key);
    }
    schema.insert("type".into(), json!("object"));
    if !schema.get("properties").is_some_and(Value::is_object) {
        schema.insert("properties".into(), json!({}));
    }
    Value::Object(schema)
}

type Client = RunningService<RoleClient, ClientConfig>;

struct Connection {
    client: Client,
    /// Stops the server's process when dropped. Declared last, so the client closes first.
    _process: Option<stdio::Process>,
}

impl Connection {
    async fn open(config: &ServerConfig) -> Result<(Self, Vec<Tool>), String> {
        let identity = Implementation::new("4harness", env!("CARGO_PKG_VERSION"));
        let client = ClientConfig::new(ClientCapabilities::default(), identity);
        // Asks for the current revision first and falls back to the `initialize` handshake.
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: None,
        };
        let mut process = None;
        let start = async {
            let client = match &config.transport {
                Transport::Stdio(command) => {
                    let (started, output, input) = command.spawn()?;
                    process = Some(started);
                    client
                        .serve_with_lifecycle((output, input), lifecycle)
                        .await
                }
                Transport::Http { url, headers, auth } => {
                    let transport = http::transport(url, headers, auth.clone())?;
                    client.serve_with_lifecycle(transport, lifecycle).await
                }
            };
            let client = client.map_err(explain_startup)?;
            let has_tools = client
                .peer_info()
                .is_none_or(|info| info.capabilities.tools.is_some());
            let tools = if has_tools {
                client
                    .list_all_tools()
                    .await
                    .map_err(|err| format!("could not list its tools: {}", chain(&err)))?
            } else {
                Vec::new()
            };
            Ok((client, tools))
        };
        let result = tokio::time::timeout(config.startup_timeout, start)
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "did not start within {}s",
                    config.startup_timeout.as_secs()
                ))
            });
        match result {
            Ok((client, tools)) => Ok((
                Self {
                    client,
                    _process: process,
                },
                tools,
            )),
            Err(mut message) => {
                // The reason is usually only in what the program printed.
                if let Some(process) = process {
                    let printed = process.last_output().await;
                    if !printed.is_empty() {
                        message = format!("{message}\n{printed}");
                    }
                }
                Err(message)
            }
        }
    }
}

fn explain_startup(err: ClientInitializeError) -> String {
    if err.is_authorization_required() {
        return "it refused the credentials, or needs some: set `auth` in config.toml. \
                Servers that only accept a browser login (OAuth) are not supported yet"
            .into();
    }
    match err {
        // The first error only says that the server is not on the current revision.
        ClientInitializeError::LegacyFallbackFailed { fallback, .. } => explain_startup(*fallback),
        ClientInitializeError::ConnectionClosed(_) => {
            "it closed the connection during startup".into()
        }
        ClientInitializeError::TransportError { error, .. } => explain_transport(&error),
        err => chain(&err),
    }
}

/// The SDK's own text names its types and leaves out why a connection failed.
fn explain_transport(err: &DynamicTransportError) -> String {
    match err.error.downcast_ref() {
        Some(StreamableHttpError::<reqwest::Error>::Client(err)) => chain(err),
        _ => chain(err.error.as_ref()),
    }
}

/// An error with its causes, without repeating a cause that is already part of the text.
fn chain(err: &dyn Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text = format!("{text}: {cause_text}");
        }
        source = cause.source();
    }
    text
}

struct Server {
    config: ServerConfig,
    connection: Mutex<Option<Arc<Connection>>>,
}

impl Server {
    /// The open connection, or a new one if the server has gone away.
    async fn connection(&self) -> Result<Arc<Connection>, String> {
        let mut current = self.connection.lock().await;
        if let Some(connection) = current.as_ref() {
            if !connection.client.is_transport_closed() {
                return Ok(connection.clone());
            }
        }
        *current = None;
        let (connection, _) = Connection::open(&self.config).await?;
        Ok(current.insert(Arc::new(connection)).clone())
    }

    async fn call(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<RawToolOutput, String> {
        let name = &self.config.name;
        let connection = self
            .connection()
            .await
            .map_err(|err| format!("MCP server `{name}` is not available: {err}"))?;
        let request = CallToolRequestParams::new(tool.to_string()).with_arguments(arguments);
        let limit = self.config.tool_timeout;
        // Dropping the call, here or when the user stops the turn, tells the server to cancel it.
        match tokio::time::timeout(limit, connection.client.call_tool(request)).await {
            Ok(Ok(result)) => Ok(render(result)),
            // Not retried: the tool may already have changed something.
            Ok(Err(ServiceError::TransportClosed)) => Err(format!(
                "MCP server `{name}` stopped before it answered, so the call may or may not have \
                 taken effect. The next call starts it again."
            )),
            Ok(Err(ServiceError::McpError(err))) => Err(err.message.into_owned()),
            Ok(Err(ServiceError::TransportSend(err))) => {
                Err(format!("MCP server `{name}`: {}", explain_transport(&err)))
            }
            Ok(Err(err)) => Err(format!("MCP server `{name}`: {}", chain(&err))),
            Err(_) => Err(format!(
                "MCP server `{name}` did not answer within {}s, so the call was cancelled. It may \
                 have taken effect.",
                limit.as_secs()
            )),
        }
    }
}

struct McpTool {
    definition: ToolDefinition,
    /// The server's own name for the tool.
    tool: String,
    server: Arc<Server>,
}

#[async_trait]
impl ToolHandler for McpTool {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    async fn execute(&self, call: &ToolCall, _ctx: &ToolExecutionContext) -> RawToolOutput {
        let arguments = match call.parse_arguments() {
            Ok(Value::Object(arguments)) => arguments,
            Ok(_) => return RawToolOutput::err("the arguments must be a JSON object"),
            Err(err) => return RawToolOutput::err(format!("invalid arguments: {err}")),
        };
        self.server
            .call(&self.tool, arguments)
            .await
            .unwrap_or_else(RawToolOutput::err)
    }
}

/// A tool result as text, which is all the model providers accept from tools.
fn render(result: CallToolResult) -> RawToolOutput {
    let mut parts: Vec<String> = result.content.iter().map(render_block).collect();
    // Servers should repeat structured results as text, but do not have to.
    let has_text = result.content.iter().any(|c| c.as_text().is_some());
    if let (false, Some(value)) = (has_text, &result.structured_content) {
        parts.push(value.to_string());
    }
    let mut output = clip_middle(&parts.join("\n"), MAX_OUTPUT_CHARS);
    if output.trim().is_empty() {
        output = "(no output)".into();
    }
    if result.is_error == Some(true) {
        RawToolOutput::err(output)
    } else {
        RawToolOutput::ok(output)
    }
}

fn render_block(block: &ContentBlock) -> String {
    let omitted =
        |kind: &str, mime: &str| format!("[{kind} ({mime}) omitted: only text is supported]");
    match block {
        ContentBlock::Text(text) => text.text.clone(),
        ContentBlock::Image(image) => omitted("image", &image.mime_type),
        ContentBlock::Audio(audio) => omitted("audio", &audio.mime_type),
        ContentBlock::Resource(resource) => match &resource.resource {
            ResourceContents::TextResourceContents { uri, text, .. } => format!("{uri}:\n{text}"),
            ResourceContents::BlobResourceContents { uri, mime_type, .. } => {
                omitted(uri, mime_type.as_deref().unwrap_or("binary"))
            }
            _ => "[unsupported content omitted]".into(),
        },
        ContentBlock::ResourceLink(link) => format!("[resource {}: {}]", link.name, link.uri),
        _ => "[unsupported content omitted]".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_fit_model_apis_and_stay_distinct() {
        assert_eq!(full_tool_name("gh", "search_code"), "mcp__gh__search_code");
        let long = "x".repeat(100);
        let names = [
            full_tool_name("gh", "a.b"),
            full_tool_name("gh", "a_b"),
            full_tool_name("gh", "a b"),
            full_tool_name("gh", &long),
            full_tool_name("gh", &format!("{long}y")),
            full_tool_name(&"s".repeat(MAX_SERVER_NAME), &long),
        ];
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
        for name in names {
            assert!(name.len() <= MAX_TOOL_NAME, "{name}");
            let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            assert!(name.chars().all(allowed), "{name}");
        }
    }

    #[test]
    fn server_names_cannot_be_confused_with_each_other() {
        for good in ["github", "my-server", "a_b", "A1"] {
            assert!(valid_server_name(good), "{good}");
        }
        let long = "s".repeat(MAX_SERVER_NAME + 1);
        for bad in ["", "a__b", "_a", "a_", "a b", "a.b", "é", &long] {
            assert!(!valid_server_name(bad), "{bad}");
        }
    }

    #[test]
    fn schemas_become_plain_objects() {
        let schema = json!({
            "type": "object",
            "properties": { "a": { "anyOf": [{ "type": "string" }] } },
            "required": ["a"],
            "oneOf": [{ "required": ["a"] }],
        });
        let fixed = parameters(schema.as_object().unwrap());
        assert!(fixed.get("oneOf").is_none());
        assert_eq!(fixed["properties"], schema["properties"]);
        assert_eq!(fixed["required"], schema["required"]);
        assert_eq!(
            parameters(&Map::new()),
            json!({ "type": "object", "properties": {} })
        );
    }

    #[test]
    fn results_become_text() {
        let result = |value: Value| render(serde_json::from_value(value).unwrap());
        let mixed = result(json!({ "content": [
            { "type": "text", "text": "hello" },
            { "type": "image", "data": "AAAA", "mimeType": "image/png" },
            { "type": "resource_link", "name": "log", "uri": "file:///log" },
            { "type": "resource", "resource": { "uri": "file:///a", "text": "body" } },
        ]}));
        assert!(!mixed.is_error);
        assert_eq!(
            mixed.output,
            "hello\n[image (image/png) omitted: only text is supported]\n\
             [resource log: file:///log]\nfile:///a:\nbody"
        );
        let structured = json!({ "content": [], "structuredContent": { "n": 1 } });
        assert_eq!(result(structured).output, r#"{"n":1}"#);
        assert_eq!(result(json!({ "content": [] })).output, "(no output)");

        let failed = json!({ "content": [{ "type": "text", "text": "no" }], "isError": true });
        assert!(result(failed).is_error);
        let huge = json!({ "content": [{ "type": "text", "text": "x".repeat(100_000) }] });
        assert!(result(huge).output.len() < MAX_OUTPUT_CHARS + 100);
    }
}
