//! Stdio servers, using a shell script that speaks the older `initialize` protocol.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use harness_mcp::{connect, Command, ServerConfig, Transport};
use harness_policy::NetworkAccess;
use harness_proto::{ToolCall, ToolSource};
use harness_sandbox::{select_sandbox, SandboxMode};
use harness_tools::{RawToolOutput, ToolExecutionContext, ToolHandler};

const SERVER: &str = r#"
reply() { printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$1"; }
text() { reply "\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"$1\"}]}"; }
while read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  case "$line" in
    *'"server/discover"'*) reply '"error":{"code":-32601,"message":"unknown method"}' ;;
    *'"initialize"'*) reply '"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"sh","version":"1"}}' ;;
    *'"tools/list"'*'"cursor"'*) reply '"result":{"tools":[{"name":"last.page","inputSchema":{"type":"object"}}]}' ;;
    *'"tools/list"'*) reply '"result":{"nextCursor":"2","tools":[{"name":"env","description":"Show\u001b[31m it","inputSchema":{"type":"object"}},{"name":"pid","inputSchema":{"type":"object"}},{"name":"die","inputSchema":{"type":"object"}},{"name":"hang","inputSchema":{"type":"object"}},{"name":"bad","inputSchema":{"type":"object"}}]}' ;;
    *'"name":"env"'*) text "given=$GIVEN home=$HOME" ;;
    *'"name":"pid"'*) text "$$" ;;
    *'"name":"die"'*) exit 1 ;;
    *'"name":"bad"'*) reply '"error":{"code":-32602,"message":"bad arguments"}' ;;
  esac
done
"#;

fn config(script: &str) -> ServerConfig {
    ServerConfig {
        name: "sh".into(),
        transport: Transport::Stdio(Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("GIVEN".into(), "yes".into()),
            ],
        }),
        tools: None,
        startup_timeout: Duration::from_secs(20),
        tool_timeout: Duration::from_secs(20),
    }
}

async fn call(tools: &[Arc<dyn ToolHandler>], name: &str) -> RawToolOutput {
    let ctx = ToolExecutionContext {
        workspace_root: std::env::temp_dir(),
        sandbox: select_sandbox(SandboxMode::Scoped),
        command_timeout: Duration::from_secs(5),
        bash_network: NetworkAccess::Deny,
    };
    let call = ToolCall {
        id: "1".into(),
        name: name.into(),
        arguments: "{}".into(),
        item_id: None,
        extra: None,
    };
    let tool = tools.iter().find(|t| t.definition().name == name).unwrap();
    tool.execute(&call, &ctx).await
}

fn names(tools: &[Arc<dyn ToolHandler>]) -> Vec<String> {
    tools.iter().map(|tool| tool.definition().name).collect()
}

fn alive(pid: &str) -> bool {
    let status = std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status();
    status.unwrap().success()
}

async fn wait_until_gone(pid: &str) {
    let started = Instant::now();
    while alive(pid) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{pid} lives on"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn offers_every_page_of_tools_and_runs_them() {
    let tools = connect(config(SERVER)).await.unwrap();
    let names = names(&tools);
    assert_eq!(names.len(), 6, "{names:?}");
    assert!(names[5].starts_with("mcp__sh__last_page_"), "{names:?}");

    let env = tools[0].definition();
    assert_eq!(env.description, "Show[31m it");
    assert_eq!(
        env.source,
        ToolSource::Mcp {
            server: "sh".into()
        }
    );

    // Only the environment it was given, not ours.
    let result = call(&tools, "mcp__sh__env").await;
    assert_eq!(result.output, "given=yes home=");
    assert!(!result.is_error);

    let refused = call(&tools, "mcp__sh__bad").await;
    assert!(refused.is_error);
    assert_eq!(refused.output, "bad arguments");
}

#[tokio::test]
async fn a_server_that_stops_is_started_again_for_the_next_call() {
    let tools = connect(config(SERVER)).await.unwrap();
    let first = call(&tools, "mcp__sh__pid").await.output;
    let died = call(&tools, "mcp__sh__die").await;
    assert!(died.is_error);
    assert!(died.output.contains("may or may not"), "{}", died.output);
    let second = call(&tools, "mcp__sh__pid").await;
    assert!(!second.is_error, "{}", second.output);
    assert_ne!(second.output, first);
}

#[tokio::test]
async fn slow_calls_time_out_and_the_tool_list_can_be_narrowed() {
    let tools = connect(ServerConfig {
        tools: Some(vec!["hang".into(), "pid".into()]),
        tool_timeout: Duration::from_millis(300),
        ..config(SERVER)
    });
    let tools = tools.await.unwrap();
    assert_eq!(names(&tools), ["mcp__sh__pid", "mcp__sh__hang"]);
    let late = call(&tools, "mcp__sh__hang").await;
    assert!(late.is_error);
    assert!(late.output.contains("did not answer"), "{}", late.output);
}

#[tokio::test]
async fn servers_and_their_children_stop_with_the_connection() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // The child ignores its closed stdin, as a badly behaved server might.
    let script = format!("sleep 600 & echo $! > '{}'\n{SERVER}", pid_file.display());
    let tools = connect(config(&script)).await.unwrap();
    let server = call(&tools, "mcp__sh__pid").await.output;
    let child = std::fs::read_to_string(&pid_file).unwrap();
    assert!(alive(&server) && alive(child.trim()));
    drop(tools);
    wait_until_gone(&server).await;
    wait_until_gone(child.trim()).await;
}

#[tokio::test]
async fn failed_starts_are_explained() {
    async fn failure(config: ServerConfig) -> String {
        match connect(config).await {
            Ok(tools) => panic!("connected: {:?}", names(&tools)),
            Err(err) => err,
        }
    }
    let crashed = failure(config("echo 'no such package' >&2; exit 1")).await;
    assert!(crashed.contains("no such package"), "{crashed}");

    let mut missing = config("");
    if let Transport::Stdio(command) = &mut missing.transport {
        command.program = Path::new("/no/such/program").into();
    }
    let missing = failure(missing).await;
    assert!(missing.contains("/no/such/program"), "{missing}");

    let silent = failure(ServerConfig {
        startup_timeout: Duration::from_millis(300),
        ..config("sleep 600")
    });
    let silent = silent.await;
    assert!(silent.contains("did not start"), "{silent}");
}
