//! Which MCP servers to use, and connecting them to an engine.
//!
//! Servers come from the operator's `config.toml` and, in ACP mode, from the client. Like
//! endpoints they are never read from a project, because a stdio server is an arbitrary program.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::future::join_all;
use harness_core::HarnessEngine;
use harness_mcp::{
    full_tool_name, valid_server_name, Command, FixedHeaders, ServerConfig, Transport,
};
use harness_policy::SecretRedactor;
use harness_providers::{is_loopback_url, NoAuth};
use harness_sandbox::{is_sensitive_env_var, mark_sensitive_env_var};
use harness_tools::ToolHandler;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::endpoint::{config_path, AuthConfig, Credentials};

/// The first run of a launcher such as `npx` downloads the server.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);
/// Stands for the workspace in `args` and `cwd`.
const WORKSPACE: &str = "{workspace}";

/// One `[mcp_servers.<name>]` table.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerEntry {
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    env_vars: Vec<String>,

    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    auth: Option<AuthConfig>,

    tools: Option<Vec<String>>,
    #[serde(default)]
    allow_tools: Vec<String>,
    startup_timeout_secs: Option<u64>,
    tool_timeout_secs: Option<u64>,
}

/// A server's name, and how to reach it or why that is not possible.
pub type Planned = (String, Result<ServerConfig>);

#[derive(Clone, Default)]
pub struct McpSettings {
    /// Off means no servers at all, whoever asks for them.
    pub enabled: bool,
    pub servers: BTreeMap<String, ServerEntry>,
    /// Where `config.toml` is.
    pub config_dir: PathBuf,
    /// Variables that a project's `.env` set. Servers only get the ones they name.
    pub project_env: Vec<String>,
}

impl McpSettings {
    /// Tools that run without asking, in the form the policy engine takes.
    pub fn allowed_tools(&self) -> Vec<String> {
        let mut allowed = Vec::new();
        for (server, entry) in &self.servers {
            for tool in &entry.allow_tools {
                allowed.push(match tool.as_str() {
                    "*" => format!("{}*", full_tool_name(server, "")),
                    tool => full_tool_name(server, tool),
                });
            }
        }
        allowed
    }

    /// The servers in `config.toml`.
    pub fn plan(&self, workspace: &Path) -> Vec<Planned> {
        if !self.enabled {
            return Vec::new();
        }
        let servers = self.servers.iter();
        servers
            .map(|(name, entry)| (name.clone(), self.resolve(name, entry.clone(), workspace)))
            .collect()
    }

    /// Adds the servers that an ACP client passed for a session. A server the operator
    /// configured keeps its name and its settings.
    pub fn plan_with_client(&self, from_client: &Value, workspace: &Path) -> Vec<Planned> {
        let mut plan = self.plan(workspace);
        if !self.enabled {
            return plan;
        }
        for server in from_client.as_array().into_iter().flatten() {
            let name = client_server_name(server["name"].as_str().unwrap_or_default());
            if self.servers.contains_key(&name) {
                tracing::info!("using MCP server `{name}` from config.toml, not the client's");
                continue;
            }
            let config = self.resolve_client(&name, server, workspace);
            plan.push((name, config));
        }
        plan
    }

    fn resolve(&self, name: &str, entry: ServerEntry, workspace: &Path) -> Result<ServerConfig> {
        if !valid_server_name(name) {
            bail!("the name must be up to 32 letters, digits, `-`, or single `_`");
        }
        let expand = |text: &str| text.replace(WORKSPACE, &workspace.to_string_lossy());
        let transport = match (entry.command, entry.url) {
            (Some(command), None) => {
                if entry.auth.is_some() || !entry.headers.is_empty() {
                    bail!("`auth` and `headers` are for servers with a `url`; use `env_vars`");
                }
                let mut env = self.base_env();
                for key in entry.env_vars {
                    // The agent's own commands must not see what a server needs it for.
                    mark_sensitive_env_var(&key);
                    let value = std::env::var(&key).map_err(|_| anyhow!("{key} is not set"))?;
                    env.insert(key, value);
                }
                env.extend(entry.env);
                Transport::Stdio(Command {
                    program: if command.contains('/') {
                        config_path(&self.config_dir, Path::new(&command))
                    } else {
                        command.into()
                    },
                    args: entry.args.iter().map(|arg| expand(arg)).collect(),
                    // Not the workspace: launchers such as `npx` prefer programs they find
                    // there, and it may be an untrusted repository.
                    cwd: match entry.cwd {
                        Some(cwd) => config_path(&self.config_dir, Path::new(&expand(&cwd))),
                        None => self.config_dir.clone(),
                    },
                    env: env.into_iter().collect(),
                })
            }
            (None, Some(url)) => {
                if !entry.args.is_empty()
                    || entry.cwd.is_some()
                    || !entry.env.is_empty()
                    || !entry.env_vars.is_empty()
                {
                    bail!("`args`, `cwd`, `env`, and `env_vars` are for servers with a `command`");
                }
                check_url(&url)?;
                let (credentials, auth) = entry.auth.unwrap_or_default().resolve(
                    None,
                    &self.config_dir,
                    &self.project_env,
                )?;
                if let Credentials::Key(key) = &credentials {
                    if !key.has_token() {
                        bail!("{} is not set", key.env_var());
                    }
                }
                let secret = !matches!(credentials, Credentials::None);
                if secret && url.starts_with("http://") && !is_loopback_url(&url) {
                    tracing::warn!(
                        "MCP server `{name}`: credentials cross the network over plain http"
                    );
                }
                Transport::Http {
                    url,
                    headers: FixedHeaders::new(entry.headers).map_err(|err| anyhow!(err))?,
                    auth,
                }
            }
            _ => bail!("set either `command` or `url`"),
        };
        let seconds = |value: Option<u64>, default| value.map_or(default, Duration::from_secs);
        Ok(ServerConfig {
            name: name.to_string(),
            transport,
            tools: entry.tools,
            startup_timeout: seconds(entry.startup_timeout_secs, STARTUP_TIMEOUT),
            tool_timeout: seconds(entry.tool_timeout_secs, TOOL_TIMEOUT),
        })
    }

    fn resolve_client(&self, name: &str, server: &Value, cwd: &Path) -> Result<ServerConfig> {
        let pairs = |key: &str| -> Result<Vec<(String, String)>> {
            let items = server[key].as_array().into_iter().flatten();
            items
                .map(|item| {
                    let pair = (item["name"].as_str(), item["value"].as_str());
                    let (Some(name), Some(value)) = pair else {
                        bail!("`{key}` must be a list of names and values");
                    };
                    Ok((name.to_string(), value.to_string()))
                })
                .collect()
        };
        let transport = match server["type"].as_str() {
            None | Some("stdio") => {
                let mut env = self.base_env();
                env.extend(pairs("env")?);
                let args = server["args"].as_array().into_iter().flatten();
                Transport::Stdio(Command {
                    program: server["command"].as_str().context("no `command`")?.into(),
                    args: args
                        .map(|arg| arg.as_str().map(str::to_string))
                        .collect::<Option<_>>()
                        .context("`args` must be strings")?,
                    // The client chose the server for this directory.
                    cwd: cwd.to_path_buf(),
                    env: env.into_iter().collect(),
                })
            }
            Some("http") => {
                let url = server["url"].as_str().context("no `url`")?;
                check_url(url)?;
                Transport::Http {
                    url: url.to_string(),
                    headers: FixedHeaders::new(pairs("headers")?).map_err(|err| anyhow!(err))?,
                    auth: Arc::new(NoAuth),
                }
            }
            Some(other) => bail!("the `{other}` transport is not supported"),
        };
        Ok(ServerConfig {
            name: name.to_string(),
            transport,
            tools: None,
            startup_timeout: STARTUP_TIMEOUT,
            tool_timeout: TOOL_TIMEOUT,
        })
    }

    /// Our environment without secrets and without anything an untrusted project set, such as
    /// `NODE_OPTIONS`.
    fn base_env(&self) -> BTreeMap<String, String> {
        std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .filter(|(key, _)| !is_sensitive_env_var(key) && !self.project_env.contains(key))
            .collect()
    }
}

fn check_url(raw: &str) -> Result<()> {
    let url = url::Url::parse(raw).map_err(|err| anyhow!("invalid url: {err}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("url must start with https:// or http://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("url must not contain credentials; use `auth`");
    }
    Ok(())
}

/// Clients use display names, which tool names cannot contain.
fn client_server_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(32)
        .collect();
    if name.is_empty() {
        "client".into()
    } else if valid_server_name(name) {
        name.into()
    } else {
        clean
    }
}

type Tools = Vec<Arc<dyn ToolHandler>>;

async fn connect((name, config): Planned) -> (String, Result<Tools, String>) {
    let result = match config {
        Ok(config) => harness_mcp::connect(config).await,
        Err(err) => Err(format!("{err:#}")),
    };
    // Servers may print their credentials when they fail.
    let result = result.map_err(|err| SecretRedactor::new().redact(&err).0);
    (name, result)
}

/// Connects to every server at once, for a report.
pub async fn connect_all(plan: Vec<Planned>) -> Vec<(String, Result<Tools, String>)> {
    join_all(plan.into_iter().map(connect)).await
}

/// Connects to the servers in the background. Turns wait until all of them are ready or have
/// failed. Yields a message for each server that failed, and ends when none are left.
pub async fn attach(
    engine: &Arc<HarnessEngine>,
    plan: Vec<Planned>,
) -> mpsc::UnboundedReceiver<String> {
    let (problems, receiver) = mpsc::unbounded_channel();
    if plan.is_empty() {
        return receiver;
    }
    let target = engine.clone();
    let task = tokio::spawn(async move {
        let connecting = plan.into_iter().map(|server| async {
            let (name, tools) = connect(server).await;
            let added = match tools {
                Ok(tools) => target
                    .replace_tools(tools, |_| false)
                    .await
                    .map_err(|tool| format!("another server already has a tool named `{tool}`")),
                Err(err) => Err(err),
            };
            if let Err(err) = added {
                let _ = problems.send(format!("MCP server `{name}` is unavailable: {err}"));
            }
        });
        join_all(connecting).await;
    });
    engine.await_tools_from(task).await;
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(config: &str) -> McpSettings {
        McpSettings {
            enabled: true,
            servers: toml::from_str(config).unwrap(),
            config_dir: "/cfg".into(),
            project_env: vec!["HOME".into()],
        }
    }

    fn only(settings: &McpSettings) -> Result<ServerConfig> {
        settings.plan(Path::new("/ws")).pop().unwrap().1
    }

    fn error(config: &str) -> String {
        match only(&settings(config)) {
            Ok(_) => panic!("accepted: {config}"),
            Err(err) => format!("{err:#}"),
        }
    }

    fn command(config: Result<ServerConfig>) -> Command {
        match config.unwrap().transport {
            Transport::Stdio(command) => command,
            Transport::Http { .. } => panic!("not a stdio server"),
        }
    }

    #[test]
    fn stdio_servers_get_no_secrets_and_nothing_a_project_set() {
        std::env::set_var("HARNESS_TEST_MCP_TOKEN", "s3cret");
        std::env::set_var("HARNESS_TEST_MCP_NAMED", "given");
        let config = "[s]\ncommand = \"npx\"\nargs = [\"--root={workspace}\"]\n";
        let plain = command(only(&settings(config)));
        assert_eq!(plain.program, Path::new("npx"));
        assert_eq!(plain.args, ["--root=/ws"]);
        assert_eq!(plain.cwd, Path::new("/cfg"));
        let has = |command: &Command, key: &str| command.env.iter().any(|(k, _)| k == key);
        assert!(has(&plain, "PATH"));
        assert!(!has(&plain, "HOME"), "set by the project");
        assert!(!has(&plain, "HARNESS_TEST_MCP_TOKEN"));

        let more = format!(
            "{config}cwd = \"{{workspace}}/sub\"\nenv = {{ A = \"b\" }}\n\
             env_vars = [\"HARNESS_TEST_MCP_TOKEN\", \"HARNESS_TEST_MCP_NAMED\"]"
        );
        let named = command(only(&settings(&more)));
        assert_eq!(named.cwd, Path::new("/ws/sub"));
        for (key, value) in [
            ("A", "b"),
            ("HARNESS_TEST_MCP_TOKEN", "s3cret"),
            ("HARNESS_TEST_MCP_NAMED", "given"),
        ] {
            assert!(named.env.contains(&(key.into(), value.into())), "{key}");
        }
        assert!(is_sensitive_env_var("HARNESS_TEST_MCP_NAMED"));

        let relative = command(only(&settings("[s]\ncommand = \"./bin/server\"")));
        assert_eq!(relative.program, Path::new("/cfg/./bin/server"));
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(error("[s]").contains("either"));
        assert!(error("[s]\ncommand = \"a\"\nurl = \"https://x\"").contains("either"));
        assert!(error("[s]\nurl = \"https://x\"\nargs = [\"a\"]").contains("`command`"));
        assert!(error("[s]\ncommand = \"a\"\nheaders = { A = \"b\" }").contains("`url`"));
        assert!(error("[s]\nurl = \"file:///x\"").contains("https://"));
        assert!(error("[s]\nurl = \"https://u:p@x\"").contains("credentials"));
        assert!(error("[a__b]\ncommand = \"a\"").contains("name"));
        let unset = "[s]\nurl = \"https://x\"\nauth = { type = \"bearer_env\", env = \"HARNESS_TEST_UNSET\" }";
        assert_eq!(error(unset), "HARNESS_TEST_UNSET is not set");
        let unset = "[s]\ncommand = \"a\"\nenv_vars = [\"HARNESS_TEST_UNSET\"]";
        assert_eq!(error(unset), "HARNESS_TEST_UNSET is not set");
    }

    #[test]
    fn allowed_tools_match_the_names_the_model_sees() {
        let settings = settings(
            "[a]\ncommand = \"x\"\nallow_tools = [\"*\"]\n\
             [b]\ncommand = \"x\"\nallow_tools = [\"read\", \"x.y\"]",
        );
        let dotted = full_tool_name("b", "x.y");
        assert_eq!(
            settings.allowed_tools(),
            ["mcp__a__*", "mcp__b__read", dotted.as_str()]
        );
    }

    #[test]
    fn client_servers_are_added_and_can_be_turned_off() {
        let mut settings = settings("[github]\ncommand = \"mine\"");
        let servers = json!([
            { "name": "github", "command": "/theirs", "args": [], "env": [] },
            { "name": "Docs (beta)", "type": "http", "url": "https://x/mcp", "headers": [
                { "name": "X-Key", "value": "k" },
            ]},
            { "name": "bad", "type": "http", "url": "https://x", "headers": [
                { "name": "X-Key", "value": "s3cret\n" },
            ]},
        ]);
        let mut plan = settings.plan_with_client(&servers, Path::new("/ws"));
        let names: Vec<&str> = plan.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["github", "Docs--beta-", "bad"]);
        let err = plan.pop().unwrap().1.err().unwrap().to_string();
        assert!(err.contains("X-Key") && !err.contains("s3cret"), "{err}");
        assert!(plan.pop().unwrap().1.is_ok());
        assert_eq!(command(plan.pop().unwrap().1).program, Path::new("mine"));

        settings.enabled = false;
        assert!(settings
            .plan_with_client(&servers, Path::new("/ws"))
            .is_empty());
    }
}
