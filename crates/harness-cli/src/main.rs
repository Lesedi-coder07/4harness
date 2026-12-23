//! `4harness` — Single-binary Enterprise Agent CLI, interactive TUI, and HTTP+SSE daemon.

mod acp;
mod endpoint;
mod gui;
mod mcp;
mod state;
mod tui;
mod web;

use std::io::{self, BufRead, IsTerminal, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use harness_core::{EngineConfig, HarnessEngine, TurnOutcome};
use harness_policy::{EnterprisePolicyEngine, NetworkAccess, PolicyConfig, SecretRedactor};
use harness_proto::{
    ApprovalRequest, PolicyDecision, ReasoningEffort, ToolSource, TurnStreamEvent,
};
use harness_providers::{ComposedHttpProvider, ModelProvider, ProviderError};
use harness_sandbox::{select_sandbox, select_sandbox_protecting, SandboxMode, SeatbeltSandbox};
use harness_storage::{EventStore, SqliteEventStore};
use tokio::sync::mpsc;

use endpoint::{Credentials, Endpoint, EndpointArgs};
use mcp::McpSettings;

const CYAN: &str = "\x1b[36m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

impl From<CliReasoningEffort> for ReasoningEffort {
    fn from(e: CliReasoningEffort) -> Self {
        match e {
            CliReasoningEffort::None => ReasoningEffort::None,
            CliReasoningEffort::Minimal => ReasoningEffort::Minimal,
            CliReasoningEffort::Low => ReasoningEffort::Low,
            CliReasoningEffort::Medium => ReasoningEffort::Medium,
            CliReasoningEffort::High => ReasoningEffort::High,
            CliReasoningEffort::Xhigh => ReasoningEffort::Xhigh,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSandbox {
    Auto,
    Seatbelt,
    Scoped,
}

impl From<CliSandbox> for SandboxMode {
    fn from(s: CliSandbox) -> Self {
        match s {
            CliSandbox::Auto => SandboxMode::Auto,
            CliSandbox::Seatbelt => SandboxMode::Seatbelt,
            CliSandbox::Scoped => SandboxMode::Scoped,
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "4harness",
    version,
    about = "Fast, security-hardened enterprise AI agent runtime (CLI + HTTP/SSE Daemon)"
)]
struct Cli {
    #[command(flatten)]
    endpoint: EndpointArgs,

    /// Optional reasoning effort tier (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`).
    #[arg(long, env = "HARNESS_REASONING_EFFORT", value_enum, global = true)]
    reasoning_effort: Option<CliReasoningEffort>,

    /// Target workspace directory (defaults to current directory).
    #[arg(short, long, global = true)]
    workspace: Option<PathBuf>,

    /// SQLite event-store path (defaults to a file per workspace in `~/.config/harness/state`).
    #[arg(long, env = "HARNESS_DB_PATH", global = true)]
    db: Option<PathBuf>,

    /// OS command sandbox driver (`auto`, `seatbelt`, or `scoped`).
    #[arg(long, value_enum, default_value_t = CliSandbox::Auto, global = true)]
    sandbox: CliSandbox,

    #[command(flatten)]
    web: web::WebArgs,

    /// Whether to use MCP servers, from `config.toml` or an ACP client.
    #[arg(long, env = "HARNESS_MCP", value_enum, default_value_t = web::Switch::On, global = true)]
    mcp: web::Switch,

    /// Automatically approve every human-in-the-loop prompt (for throwaway CI environments).
    #[arg(short = 'y', long, global = true)]
    yes: bool,

    /// Use the plain line-based REPL instead of the terminal UI.
    #[arg(long, global = true)]
    plain: bool,

    /// Direct one-shot prompt shortcut (`4harness "explain this repository"`).
    #[arg(value_name = "PROMPT")]
    prompt: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run a single prompt against the workspace and stream tool execution live.
    Run {
        /// Prompt to execute.
        prompt: String,
        /// Resume an existing session ID instead of starting a new session.
        #[arg(short, long)]
        session: Option<String>,
    },

    /// Start an interactive multi-turn agent REPL in the terminal.
    Chat {
        /// Resume an existing session ID.
        #[arg(short, long)]
        session: Option<String>,
    },

    /// Open the graphical interface in your browser. It is served on this machine only.
    Gui {
        /// Port to use (defaults to 4801, or any free one if that is taken).
        #[arg(long)]
        port: Option<u16>,
        /// Print the sign-in link without opening a browser.
        #[arg(long)]
        no_open: bool,
    },

    /// Start the headless HTTP + SSE daemon and remote worker coordinator.
    Serve {
        /// Socket address to bind.
        #[arg(long, env = "HARNESS_BIND", default_value = "127.0.0.1:4800")]
        bind: SocketAddr,
    },

    /// Run as an Agent Client Protocol (ACP) agent on stdin/stdout, for T3 Code, Zed, and others.
    ///
    /// The client starts this command and chooses the working directory of each session.
    Acp,

    /// Inspect or cryptographically verify tamper-evident session event logs.
    Sessions {
        #[command(subcommand)]
        action: SessionCommands,
    },

    /// List built-in native Rust tools and their JSON schemas.
    Tools {
        /// Print full JSON schemas.
        #[arg(long)]
        json: bool,
    },

    /// Connect to the MCP servers in `config.toml` and list their tools.
    Mcp,

    /// Check API credentials, OS sandbox support, and SQLite WAL health.
    Doctor,
}

#[derive(Subcommand, Debug)]
enum SessionCommands {
    /// List recent sessions in the SQLite event store.
    List,
    /// Print every hash-chained event in a session.
    Inspect { session_id: String },
    /// Cryptographically verify the SHA-256 event hash chain of a session.
    Verify { session_id: String },
}

/// How long MCP servers get to exit when the program ends.
const EXIT_GRACE: Duration = Duration::from_secs(1);

#[tokio::main]
async fn main() -> Result<()> {
    let result = run().await;
    harness_sandbox::stop_running_commands(EXIT_GRACE).await;
    result
}

async fn run() -> Result<()> {
    let project_env = load_env_files();
    tokio::spawn(async {
        let signal = harness_sandbox::termination_signal().await;
        harness_sandbox::kill_running_commands();
        std::process::exit(128 + signal);
    });
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    let endpoint = || resolve_endpoint(&cli, &matches, &project_env);
    let mcp = || {
        let enabled = cli.mcp == web::Switch::On;
        let config_dir = global_config_dir();
        cli.endpoint
            .mcp_settings(enabled, config_dir.as_deref(), &project_env)
    };
    let use_tui = !cli.plain
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && match &cli.command {
            None => cli.prompt.is_none(),
            Some(command) => matches!(command, Commands::Chat { .. }),
        };
    // Log lines would corrupt the TUI's repainted region, so it runs without a subscriber.
    if !use_tui {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,rmcp=off"));
        let logs = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false);
        if matches!(cli.command, Some(Commands::Acp)) {
            // The protocol owns stdout.
            logs.with_writer(io::stderr).with_ansi(false).init();
        } else {
            logs.init();
        }
    }

    // Each ACP session names its own workspace, which decides the database too.
    if matches!(cli.command, Some(Commands::Acp)) {
        let (endpoint, mcp) = (endpoint()?, mcp()?);
        return run_acp(cli, endpoint, mcp).await;
    }

    let workspace = resolve_workspace(cli.workspace.as_deref())?;
    let db_path = match (&cli.db, &cli.command) {
        (Some(path), _) => path.clone(),
        // Needs no database, so it must not fail for want of one.
        (None, Some(Commands::Tools { .. } | Commands::Mcp)) => PathBuf::new(),
        (None, _) => state::default_db_path(global_config_dir().as_deref(), &workspace)?,
    };

    if use_tui {
        let session = match &cli.command {
            Some(Commands::Chat { session }) => session.clone(),
            _ => None,
        };
        return run_tui(&cli, endpoint()?, &mcp()?, workspace, db_path, session).await;
    }

    match (&cli.command, &cli.prompt) {
        (Some(Commands::Acp), _) => unreachable!("handled before the workspace is resolved"),
        (Some(Commands::Tools { json }), _) => {
            let reg = cli.web.build_tools(&cli.web.policy()?, &endpoint()?)?;
            let defs = reg.definitions();
            if *json {
                println!("{}", serde_json::to_string_pretty(&defs)?);
            } else {
                println!("{BOLD}Built-in Native Rust Tools ({}):{RESET}", defs.len());
                for d in defs {
                    println!("  {CYAN}{:<14}{RESET} {}", d.name, d.description);
                }
            }
            Ok(())
        }
        (Some(Commands::Doctor), _) => {
            run_doctor(&cli, &endpoint()?, &mcp()?, &workspace, &db_path).await?;
            Ok(())
        }
        (Some(Commands::Mcp), _) => return list_mcp_tools(&mcp()?, &workspace).await,
        (Some(Commands::Sessions { action }), _) => {
            let store = SqliteEventStore::open(&db_path)?;
            run_session_command(&store, action).await?;
            Ok(())
        }
        (Some(Commands::Serve { bind }), _) => {
            let endpoint = endpoint()?;
            let (token, token_source) = state::server_token(
                global_config_dir().as_deref(),
                std::env::var(state::TOKEN_ENV).ok(),
            )?;
            endpoint.require_key()?;
            let (engine, setup) =
                build_daemon_engine(&cli, &endpoint, &mcp()?, &workspace, &db_path).await?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            println!(
                "{BOLD}{GREEN}⚡ 4Harness daemon listening on http://{bind}{RESET}\n  \
                 {DIM}Model:{RESET}     {} ({})\n  \
                 {DIM}Sandbox:{RESET}   {}\n  \
                 {DIM}Workspace:{RESET} {}\n  \
                 {DIM}Store:{RESET}     {}\n  \
                 {DIM}Token:{RESET}     {token_source}",
                endpoint.model,
                endpoint.name,
                engine.sandbox_driver_name(),
                workspace.display(),
                db_path.display()
            );
            let daemon = harness_server::Daemon {
                engine,
                workspace,
                token,
                logins: Arc::default(),
                controls: Some(setup),
            };
            harness_server::serve(listener, daemon).await?;
            Ok(())
        }
        (Some(Commands::Gui { port, no_open }), _) => {
            // Starts without an API key; the page can supply one.
            let (engine, setup) =
                build_daemon_engine(&cli, &endpoint()?, &mcp()?, &workspace, &db_path).await?;
            gui::run(engine, setup, workspace, *port, !no_open).await
        }
        (Some(Commands::Run { prompt, session }), _) => {
            let endpoint = endpoint()?;
            let (engine, _) =
                build_live_engine(&cli, &endpoint, &mcp()?, &workspace, &db_path).await?;
            let session_id = match session {
                Some(id) => id.clone(),
                None => {
                    engine
                        .create_session(&workspace, Some(&endpoint.model), None)
                        .await?
                }
            };
            execute_interactive_turn(&engine, &session_id, prompt, cli.yes).await?;
            Ok(())
        }
        (Some(Commands::Chat { session }), _) => {
            let endpoint = endpoint()?;
            let (engine, provider) =
                build_live_engine(&cli, &endpoint, &mcp()?, &workspace, &db_path).await?;
            let session_id = match session {
                Some(id) => id.clone(),
                None => {
                    engine
                        .create_session(&workspace, Some(&endpoint.model), None)
                        .await?
                }
            };
            run_repl(&cli, &endpoint, &engine, &provider, &db_path, &session_id).await?;
            Ok(())
        }
        (None, Some(direct_prompt)) => {
            let endpoint = endpoint()?;
            let (engine, _) =
                build_live_engine(&cli, &endpoint, &mcp()?, &workspace, &db_path).await?;
            let session_id = engine
                .create_session(&workspace, Some(&endpoint.model), None)
                .await?;
            execute_interactive_turn(&engine, &session_id, direct_prompt, cli.yes).await?;
            Ok(())
        }
        (None, None) => {
            let endpoint = endpoint()?;
            let (engine, provider) =
                build_live_engine(&cli, &endpoint, &mcp()?, &workspace, &db_path).await?;
            let session_id = engine
                .create_session(&workspace, Some(&endpoint.model), None)
                .await?;
            run_repl(&cli, &endpoint, &engine, &provider, &db_path, &session_id).await?;
            Ok(())
        }
    }
}

/// User-level config directory: `$HARNESS_HOME`, else `$XDG_CONFIG_HOME/harness`,
/// else `~/.config/harness`.
fn global_config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("HARNESS_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("harness"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config").join("harness"))
}

/// Load `.env` files without overriding variables already set in the shell.
/// Precedence: shell env > project `.env` (cwd or ancestors) > global `~/.config/harness/.env`.
/// The global file lets an installed `4harness` binary run from any directory.
/// Network policy and the choice of model server are never read from a project; see `web::operator_only`.
/// Returns the names of the variables that a project set.
fn load_env_files() -> Vec<String> {
    let mut from_project = Vec::new();
    if let Ok(vars) = dotenvy::dotenv_iter() {
        for (key, value) in vars.map_while(Result::ok) {
            if web::operator_only(&key) {
                eprintln!("{YELLOW}Ignoring {key} from the project .env; set it in your shell or global config{RESET}");
            } else if std::env::var_os(&key).is_none() {
                std::env::set_var(&key, value);
                from_project.push(key);
            }
        }
    }
    if let Some(global) = global_config_dir().map(|d| d.join(".env")) {
        if global.is_file() {
            let _ = dotenvy::from_path(&global);
        }
    }
    from_project
}

fn resolve_workspace(explicit: Option<&Path>) -> Result<PathBuf> {
    let raw = match explicit {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("failed to read current working directory")?,
    };
    Ok(std::fs::canonicalize(&raw).unwrap_or(raw))
}

fn resolve_endpoint(cli: &Cli, matches: &ArgMatches, project_env: &[String]) -> Result<Endpoint> {
    let config_dir = global_config_dir();
    cli.endpoint
        .resolve(matches, config_dir.as_deref(), project_env)
}

/// Prints problems with MCP servers until all of them are ready or have failed.
async fn attach_mcp(engine: &Arc<HarnessEngine>, mcp: &McpSettings, workspace: &Path) {
    let mut problems = mcp::attach(engine, mcp.plan(workspace)).await;
    while let Some(problem) = problems.recv().await {
        eprintln!("{YELLOW}! {problem}{RESET}");
    }
}

async fn list_mcp_tools(mcp: &McpSettings, workspace: &Path) -> Result<()> {
    if mcp.servers.is_empty() {
        println!(
            "No MCP servers. Add [mcp_servers.<name>] tables to ~/.config/harness/config.toml."
        );
        return Ok(());
    }
    let allowed = mcp.allowed_tools();
    let mut failed = 0;
    for (server, tools) in mcp::connect_all(mcp.plan(workspace)).await {
        match tools {
            Ok(tools) => {
                println!(
                    "{GREEN}✓{RESET} {BOLD}{server}{RESET} ({} tools)",
                    tools.len()
                );
                let whole_server = format!("{}*", harness_mcp::full_tool_name(&server, ""));
                for tool in tools {
                    let def = tool.definition();
                    let free = allowed.contains(&whole_server) || allowed.contains(&def.name);
                    let gate = if free { "allowed" } else { "asks" };
                    println!(
                        "    {CYAN}{}{RESET} {DIM}[{gate}]{RESET} {}",
                        def.name,
                        first_line(&def.description)
                    );
                }
            }
            Err(err) => {
                failed += 1;
                println!("{RED}✗{RESET} {BOLD}{server}{RESET} {err}");
            }
        }
    }
    if failed > 0 {
        anyhow::bail!("{failed} of {} MCP servers unavailable", mcp.servers.len());
    }
    Ok(())
}

/// The first line of a tool's description. Those of MCP tools can be pages long.
fn first_line(description: &str) -> String {
    let line = description.lines().next().unwrap_or_default();
    if line.chars().count() > 160 {
        line.chars().take(160).chain(['…']).collect()
    } else {
        line.to_string()
    }
}

type LiveEngine = (Arc<HarnessEngine>, Arc<ComposedHttpProvider>);

async fn build_live_engine(
    cli: &Cli,
    endpoint: &Endpoint,
    mcp: &McpSettings,
    workspace: &Path,
    db_path: &Path,
) -> Result<LiveEngine> {
    endpoint.require_key()?;
    let provider = Arc::new(endpoint.provider()?);
    let engine = assemble_engine(cli, endpoint, mcp, db_path, provider.clone())?;
    attach_mcp(&engine, mcp, workspace).await;
    Ok((engine, provider))
}

/// An engine for the daemon and the GUI, whose sessions can run at once on different models.
async fn build_daemon_engine(
    cli: &Cli,
    endpoint: &Endpoint,
    mcp: &McpSettings,
    workspace: &Path,
    db_path: &Path,
) -> Result<(Arc<HarnessEngine>, Arc<gui::Setup>)> {
    let router = Arc::new(gui::ModelRouter::new(endpoint.clone())?);
    let engine = assemble_engine(cli, endpoint, mcp, db_path, router.clone())?;
    let servers = mcp.plan(workspace);
    let setup = Arc::new(gui::Setup {
        router,
        db_path: db_path.to_path_buf(),
        auto_approve: cli.yes,
        mcp_servers: servers.iter().map(|(name, _)| name.clone()).collect(),
        mcp_problems: Default::default(),
    });
    let mut problems = mcp::attach(&engine, servers).await;
    let seen = setup.clone();
    tokio::spawn(async move {
        while let Some(problem) = problems.recv().await {
            eprintln!("{YELLOW}! {problem}{RESET}");
            let mut all = seen.mcp_problems.lock().expect("mcp lock poisoned");
            all.push(problem);
        }
    });
    Ok((engine, setup))
}

/// A daemon has nobody watching by default, so its commands stay offline unless configured.
fn bash_network(cli: &Cli) -> NetworkAccess {
    match (cli.web.bash_network, &cli.command) {
        (Some(access), _) => access.into(),
        (None, Some(Commands::Serve { .. })) => NetworkAccess::Deny,
        (None, _) => NetworkAccess::Ask,
    }
}

fn assemble_engine(
    cli: &Cli,
    endpoint: &Endpoint,
    mcp: &McpSettings,
    db_path: &Path,
    provider: Arc<dyn ModelProvider>,
) -> Result<Arc<HarnessEngine>> {
    let store = Arc::new(SqliteEventStore::open(db_path)?);
    let protected_paths = state::protected_paths(global_config_dir().as_deref(), db_path);
    let sandbox = select_sandbox_protecting(cli.sandbox.into(), protected_paths.clone());
    let bash_network = bash_network(cli);
    let web_policy = cli.web.policy()?;
    let tools = cli.web.build_tools(&web_policy, endpoint)?;
    let policy = EnterprisePolicyEngine::new(PolicyConfig {
        bash_network,
        bash_network_enforced: sandbox.enforces_network_isolation(),
        bash_allow: cli.web.bash_allow.clone(),
        secret_files_enforced: sandbox.enforces_secret_files(),
        protected_paths,
        mcp_allow: mcp.allowed_tools(),
        ..PolicyConfig::default()
    })
    .with_web_policy(web_policy);
    let policy = Arc::new(policy);
    let redactor = Arc::new(SecretRedactor::new());
    let engine_config = EngineConfig {
        bash_network,
        reasoning_effort: cli.reasoning_effort.map(Into::into),
        ..EngineConfig::default()
    };

    Ok(Arc::new(HarnessEngine::new(
        store,
        provider,
        policy,
        redactor,
        tools,
        sandbox,
        engine_config,
    )))
}

async fn run_acp(cli: Cli, endpoint: Endpoint, mcp: McpSettings) -> Result<()> {
    let auto_approve = cli.yes;
    let session_endpoint = endpoint.clone();
    let session_mcp = mcp.clone();
    let open = move |cwd: &Path| -> Result<acp::Backend> {
        let db_path = match &cli.db {
            Some(path) => path.clone(),
            None => state::default_db_path(global_config_dir().as_deref(), cwd)?,
        };
        let provider = Arc::new(session_endpoint.provider()?);
        let engine = assemble_engine(
            &cli,
            &session_endpoint,
            &session_mcp,
            &db_path,
            provider.clone(),
        )?;
        Ok(acp::Backend {
            engine,
            provider: Some(provider),
        })
    };
    let options = acp::AcpOptions {
        endpoint,
        open: Box::new(open),
        mcp,
        auto_approve,
    };
    let input = tokio::io::BufReader::new(tokio::io::stdin());
    acp::serve(options, input, tokio::io::stdout()).await?;
    Ok(())
}

/// Launch the terminal UI. It starts without an API key; `/key` can supply one.
async fn run_tui(
    cli: &Cli,
    endpoint: Endpoint,
    mcp: &McpSettings,
    workspace: PathBuf,
    db_path: PathBuf,
    session: Option<String>,
) -> Result<()> {
    let provider = Arc::new(endpoint.provider()?);
    let engine = assemble_engine(cli, &endpoint, mcp, &db_path, provider.clone())?;
    let servers = mcp.plan(&workspace);
    let mcp_servers = servers.iter().map(|(name, _)| name.clone()).collect();
    let mcp_problems = mcp::attach(&engine, servers).await;
    let resumed = session.is_some();
    let session_id = match session {
        Some(id) => id,
        None => {
            engine
                .create_session(&workspace, Some(&endpoint.model), None)
                .await?
        }
    };
    tui::run(tui::TuiOptions {
        engine,
        provider,
        endpoint,
        session_id,
        resumed,
        workspace,
        db_path,
        auto_approve: cli.yes,
        mcp_servers,
        mcp_problems,
    })
    .await
}

async fn execute_interactive_turn(
    engine: &HarnessEngine,
    session_id: &str,
    prompt: &str,
    auto_approve: bool,
) -> Result<()> {
    let (tx, rx) = mpsc::unbounded_channel();
    let printer = spawn_terminal_stream_renderer(rx);
    let mut outcome = engine.run_turn(session_id, prompt, Some(tx)).await?;
    let _ = printer.await;

    while let TurnOutcome::PausedForApproval { approval, .. } = outcome {
        let approved = prompt_user_for_approval(&approval, auto_approve)?;
        let (tx_next, rx_next) = mpsc::unbounded_channel();
        let printer_next = spawn_terminal_stream_renderer(rx_next);
        outcome = engine
            .resolve_approval(
                session_id,
                &approval.approval_id,
                approved,
                "local-cli-operator",
                None,
                Some(tx_next),
            )
            .await?;
        let _ = printer_next.await;
    }

    if let TurnOutcome::Completed { steps, usage, .. } = outcome {
        let reasoning_note = if usage.reasoning_tokens > 0 {
            format!(", reasoning={}", usage.reasoning_tokens)
        } else {
            String::new()
        };
        println!(
            "\n{DIM}── session={session_id} · steps={steps} · tokens={} (in={}, cached={}, out={}{reasoning_note}) ──{RESET}",
            usage.total_tokens, usage.input_tokens, usage.cached_input_tokens, usage.output_tokens
        );
    }

    Ok(())
}

fn spawn_terminal_stream_renderer(
    mut rx: mpsc::UnboundedReceiver<TurnStreamEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut streaming_text = false;

        while let Some(ev) = rx.recv().await {
            match ev {
                TurnStreamEvent::ReasoningDelta { delta } => {
                    print!("{DIM}{delta}{RESET}");
                    let _ = io::stdout().flush();
                    streaming_text = true;
                }
                TurnStreamEvent::TextDelta { delta } => {
                    print!("{delta}");
                    let _ = io::stdout().flush();
                    streaming_text = true;
                }
                TurnStreamEvent::ToolCallReady { tool_call } => {
                    if streaming_text {
                        println!();
                        streaming_text = false;
                    }
                    let compact_args: String = tool_call.arguments.chars().take(120).collect();
                    println!(
                        "{CYAN}▸ {BOLD}{}{RESET} {DIM}{}{RESET}",
                        tool_call.name, compact_args
                    );
                }
                TurnStreamEvent::PolicyEvaluated {
                    tool_name,
                    decision,
                    ..
                } => match decision {
                    PolicyDecision::Allow => {}
                    PolicyDecision::RequireApproval { reason } => {
                        println!("{YELLOW}⚠ Policy gate on `{tool_name}`: {reason}{RESET}");
                    }
                    PolicyDecision::Deny { reason } => {
                        println!("{RED}✗ Policy blocked `{tool_name}`: {reason}{RESET}");
                    }
                },
                TurnStreamEvent::ToolExecutionCompleted { result } => {
                    let status_badge = if result.is_error {
                        format!("{RED}✗ error{RESET}")
                    } else {
                        format!("{GREEN}✓ ok{RESET}")
                    };
                    let redact_note = if result.redactions_applied > 0 {
                        format!(
                            " · {YELLOW}{} secret(s) redacted{RESET}",
                            result.redactions_applied
                        )
                    } else {
                        String::new()
                    };
                    println!(
                        "  {status_badge} {DIM}{} ({}ms){RESET}{redact_note}",
                        result.name, result.duration_ms
                    );
                    if let Some(diff) = &result.diff {
                        print_colored_diff(diff);
                    }
                }
                TurnStreamEvent::Error { message } => {
                    if streaming_text {
                        println!();
                        streaming_text = false;
                    }
                    eprintln!("{RED}Error: {message}{RESET}");
                }
                _ => {}
            }
        }
        if streaming_text {
            println!();
        }
    })
}

fn print_colored_diff(diff: &str) {
    for (idx, line) in diff.lines().enumerate() {
        if idx >= 24 {
            println!("    {DIM}... (diff preview truncated){RESET}");
            break;
        }
        if line.starts_with('+') && !line.starts_with("+++") {
            println!("    {GREEN}{line}{RESET}");
        } else if line.starts_with('-') && !line.starts_with("---") {
            println!("    {RED}{line}{RESET}");
        } else if line.starts_with("@@") {
            println!("    {CYAN}{line}{RESET}");
        }
    }
}

fn prompt_user_for_approval(approval: &ApprovalRequest, auto_approve: bool) -> Result<bool> {
    println!(
        "\n{YELLOW}{BOLD}Approval Required:{RESET} {}\n  {DIM}Tool:{RESET} {}\n  {DIM}Args:{RESET} {}",
        approval.reason, approval.tool_call.name, approval.tool_call.arguments
    );
    if auto_approve {
        println!("{GREEN}Auto-approved via --yes{RESET}");
        return Ok(true);
    }
    print!("{BOLD}Approve execution? [y/N]: {RESET}");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let trimmed = answer.trim().to_ascii_lowercase();
    Ok(trimmed == "y" || trimmed == "yes")
}

async fn run_repl(
    cli: &Cli,
    endpoint: &Endpoint,
    engine: &HarnessEngine,
    provider: &ComposedHttpProvider,
    db_path: &Path,
    session_id: &str,
) -> Result<()> {
    let summary = engine.get_session(session_id).await?;
    let workspace = summary.workspace_root.clone();
    let mut model = summary.model;
    endpoint.sync_dialect(provider, &model).await;
    println!(
        "{BOLD}⚡ 4Harness v{}{RESET} · model={CYAN}{}{RESET} · sandbox={GREEN}{}{RESET}\n\
         {DIM}Workspace: {} · Session: {session_id}{RESET}\n\
         {DIM}Type a prompt, or `/model`, `/tools`, `/verify`, `/events`, `/session`, `/quit`.{RESET}\n",
        env!("CARGO_PKG_VERSION"),
        model,
        engine.sandbox_driver_name(),
        workspace,
    );

    let stdin = io::stdin();
    loop {
        print!("{BOLD}{CYAN}harness>{RESET} ");
        io::stdout().flush()?;

        let mut line = String::new();
        let bytes = stdin.lock().read_line(&mut line)?;
        if bytes == 0 {
            println!();
            break;
        }
        let input = line.trim();
        if input.is_empty() {
            continue;
        }

        match input {
            "/quit" | "/exit" => break,
            command if command == "/model" || command.starts_with("/model ") => {
                let mut choice = command["/model".len()..].trim().to_string();
                if choice.is_empty() {
                    choice = prompt_for_model(provider, &model).await?;
                }
                if choice.is_empty() {
                    println!("  Kept model {model}");
                    continue;
                }
                match engine
                    .store()
                    .update_session_model(session_id, &choice)
                    .await
                {
                    Ok(()) => {
                        model = choice;
                        endpoint.sync_dialect(provider, &model).await;
                        println!("  {GREEN}Model set to {model}{RESET}");
                    }
                    Err(err) => eprintln!("{RED}✗ {err}{RESET}"),
                }
            }
            "/help" => {
                println!(
                    "  {CYAN}/model{RESET}    Pick a model, or /model <name>\n  \
                     {CYAN}/tools{RESET}    List active native & remote tools\n  \
                     {CYAN}/verify{RESET}   Cryptographically verify this session's SHA-256 event hash chain\n  \
                     {CYAN}/events{RESET}   Show persisted event envelopes for this session\n  \
                     {CYAN}/session{RESET}  Show session metadata & SQLite WAL location\n  \
                     {CYAN}/quit{RESET}     Exit REPL"
                );
            }
            "/tools" => {
                for t in engine.tool_definitions().await {
                    let badge = match t.source {
                        ToolSource::NativeRust => "rust",
                        ToolSource::RemoteWorker { .. } => "worker",
                        ToolSource::Mcp { .. } => "mcp",
                    };
                    println!("  {CYAN}{:<16}{RESET} {DIM}[{badge}]{RESET} {}", t.name, first_line(&t.description));
                }
            }
            "/verify" => match engine.store().verify_session_chain(session_id).await {
                Ok(count) => println!(
                    "{GREEN}✓ Verified {count} SHA-256 hash-chained events with zero tampering.{RESET}"
                ),
                Err(err) => eprintln!("{RED}✗ Integrity error: {err}{RESET}"),
            },
            "/events" => {
                let events = engine.store().load_events(session_id).await?;
                for e in events {
                    println!(
                        "  #{:<3} {DIM}{}..{}{RESET} {:?}",
                        e.seq,
                        &e.event_hash[..8],
                        &e.event_hash[56..],
                        std::mem::discriminant(&e.event)
                    );
                }
            }
            "/session" => {
                println!(
                    "  Session:   {session_id}\n  Model:     {}\n  Sandbox:   {}\n  Workspace: {}\n  Database:  {}",
                    model,
                    engine.sandbox_driver_name(),
                    workspace,
                    db_path.display()
                );
            }
            prompt => {
                if let Err(err) =
                    execute_interactive_turn(engine, session_id, prompt, cli.yes).await
                {
                    eprintln!("{RED}Turn failed: {err}{RESET}");
                }
            }
        }
    }

    Ok(())
}

/// Numbered model list for the line REPL. An empty answer keeps the current model.
async fn prompt_for_model(provider: &ComposedHttpProvider, current: &str) -> Result<String> {
    let models = match provider.list_models().await {
        Ok(models) => models,
        Err(err) => {
            eprintln!("{RED}Could not list models: {err}{RESET}");
            eprintln!("  Current model is {current}. Switch with /model <name>");
            return Ok(String::new());
        }
    };
    for (i, id) in models.iter().enumerate() {
        let mark = if id == current { " ✔" } else { "" };
        println!("  {:>3}. {id}{GREEN}{mark}{RESET}", i + 1);
    }
    print!("{BOLD}Number or name (enter to cancel): {RESET}");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim();
    Ok(match answer.parse::<usize>() {
        Ok(n) => n
            .checked_sub(1)
            .and_then(|i| models.get(i))
            .cloned()
            .unwrap_or_default(),
        Err(_) => answer.to_string(),
    })
}

async fn run_session_command(store: &SqliteEventStore, cmd: &SessionCommands) -> Result<()> {
    match cmd {
        SessionCommands::List => {
            let list = store.list_sessions(30).await?;
            if list.is_empty() {
                println!("No sessions recorded yet.");
            } else {
                for s in list {
                    println!(
                        "{CYAN}{}{RESET}  model={:<12} events={:<4} status={:?}  updated={}",
                        s.session_id,
                        s.model,
                        s.event_count,
                        s.status,
                        s.updated_at.to_rfc3339()
                    );
                }
            }
        }
        SessionCommands::Inspect { session_id } => {
            let events = store.load_events(session_id).await?;
            println!("{}", serde_json::to_string_pretty(&events)?);
        }
        SessionCommands::Verify { session_id } => {
            let count = store.verify_session_chain(session_id).await?;
            println!(
                "{GREEN}✓ Session `{session_id}` verified ({count} SHA-256 hash-chained events intact).{RESET}"
            );
        }
    }
    Ok(())
}

async fn run_doctor(
    cli: &Cli,
    endpoint: &Endpoint,
    mcp: &McpSettings,
    workspace: &Path,
    db_path: &Path,
) -> Result<()> {
    println!("{BOLD}4Harness Environment Doctor{RESET}");
    println!(
        "  {GREEN}✓{RESET} Endpoint:        {} ({})",
        endpoint.name, endpoint.base_url
    );
    match &endpoint.credentials {
        Credentials::None => println!("  {GREEN}✓{RESET} Credentials:     none needed"),
        Credentials::Command(program) => {
            println!("  {GREEN}✓{RESET} Credentials:     tokens from `{program}`");
        }
        Credentials::Key(key) => match key.masked_token() {
            Some(masked) => println!(
                "  {GREEN}✓{RESET} Credentials:     {} configured ({masked})",
                key.env_var()
            ),
            None => println!(
                "  {YELLOW}!{RESET} Credentials:     {} not set (export it, create `.env`, or add it to {})",
                key.env_var(),
                global_config_dir()
                    .map(|d| d.join(".env").display().to_string())
                    .unwrap_or_else(|| "~/.config/harness/.env".into())
            ),
        },
    }
    if endpoint.sends_credentials_in_clear() {
        println!("  {YELLOW}!{RESET} Encryption:      credentials and prompts cross the network over plain http");
    }

    let effort_label = cli
        .reasoning_effort
        .map(|e| format!(", reasoning_effort={}", ReasoningEffort::from(e).as_str()))
        .unwrap_or_default();
    println!(
        "  {GREEN}✓{RESET} Model & Dialect: {} ({:?}{effort_label})",
        endpoint.model,
        endpoint.dialect_for(&endpoint.model)
    );
    // Private servers fail in more ways than a missing key: DNS, VPN, certificates, tokens.
    if !endpoint.is_builtin() {
        let (mark, status) = check_connection(endpoint).await;
        println!("  {mark}{RESET} Connection:      {status}");
    }
    println!(
        "  {GREEN}✓{RESET} macOS Seatbelt:  {}",
        if SeatbeltSandbox::is_supported() {
            "available (kernel write containment active)"
        } else {
            "unavailable on this host (using secret-scrubbed scoped-process sandbox)"
        }
    );
    if select_sandbox(cli.sandbox.into()).enforces_network_isolation() {
        println!(
            "  {GREEN}✓{RESET} Bash network:    off unless approved (enforced by the OS sandbox)"
        );
    } else {
        println!("  {YELLOW}!{RESET} Bash network:    not enforced by this sandbox; only recognizable network commands are gated");
    }
    let _store = SqliteEventStore::open(db_path)?;
    println!("  {GREEN}✓{RESET} SQLite WAL DB:   {}", db_path.display());
    println!("  {GREEN}✓{RESET} Workspace Root:  {}", workspace.display());
    for (server, tools) in mcp::connect_all(mcp.plan(workspace)).await {
        match tools {
            Ok(tools) => println!(
                "  {GREEN}✓{RESET} MCP server:      {server} ({} tools)",
                tools.len()
            ),
            Err(err) => println!("  {RED}✗{RESET} MCP server:      {server}: {err}"),
        }
    }
    Ok(())
}

/// Asks the server for its models, which is free and needs the same access as a prompt.
async fn check_connection(endpoint: &Endpoint) -> (String, String) {
    let models = match endpoint.provider() {
        Ok(provider) => provider.list_all_models().await,
        Err(err) => return (format!("{RED}✗"), format!("{err:#}")),
    };
    match models {
        Ok(models) if models.contains(&endpoint.model) => {
            (format!("{GREEN}✓"), "reachable, model available".into())
        }
        Ok(_) => (
            format!("{YELLOW}!"),
            format!(
                "reachable, but `{}` is not in its model list",
                endpoint.model
            ),
        ),
        // Bedrock's runtime and Vertex have no model list.
        Err(ProviderError::Api {
            status: 404 | 405, ..
        }) => (
            format!("{YELLOW}!"),
            "reachable, but it has no model list, so the model and credentials were not checked"
                .into(),
        ),
        Err(err) => {
            // reqwest reports the useful part, such as a bad certificate, as the source.
            let err = anyhow::Error::new(err);
            (format!("{RED}✗"), format!("{err:#}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_providers::OpenAiDialectKind;

    fn endpoint(args: &[&str]) -> Endpoint {
        let matches = Cli::command().try_get_matches_from(args).unwrap();
        let cli = Cli::from_arg_matches(&matches).unwrap();
        cli.endpoint.resolve(&matches, None, &[]).unwrap()
    }

    #[test]
    fn bash_network_is_gated_by_default_and_off_for_the_daemon() {
        let access = |args: &[&str]| bash_network(&Cli::try_parse_from(args).unwrap());
        assert_eq!(access(&["harness"]), NetworkAccess::Ask);
        assert_eq!(access(&["harness", "serve"]), NetworkAccess::Deny);
        let explicit = ["harness", "serve", "--bash-network", "ask"];
        assert_eq!(access(&explicit), NetworkAccess::Ask);
    }

    #[test]
    fn web_flags_control_which_tools_exist() {
        let tools = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).unwrap();
            let policy = cli.web.policy().unwrap();
            let reg = cli.web.build_tools(&policy, &endpoint(args)).unwrap();
            (
                reg.get("web_fetch").is_some(),
                reg.get("web_search").is_some(),
            )
        };
        let openai = "https://api.openai.com/v1";
        assert_eq!(tools(&["harness", "--base-url", openai]), (true, true));
        assert_eq!(
            tools(&["harness", "--base-url", "http://llm.corp/v1"]),
            (true, false)
        );
        assert_eq!(tools(&["harness", "--web", "off"]), (false, false));
        let bad = Cli::try_parse_from(["harness", "--web-allow", "https://a.b/c"]).unwrap();
        assert!(bad.web.policy().is_err());
    }

    #[test]
    fn project_env_cannot_loosen_network_policy_or_redirect_the_api_key() {
        for key in [
            "HARNESS_WEB",
            "HARNESS_WEB_ALLOW",
            "HARNESS_MCP",
            "HARNESS_BASH_NETWORK",
            "HARNESS_BASH_ALLOW",
            "HARNESS_DB_PATH",
            "HARNESS_SERVER_TOKEN",
            "HARNESS_HOME",
            "OPENAI_BASE_URL",
            "HARNESS_ENDPOINT",
            "HARNESS_CONFIG",
            "HTTPS_PROXY",
            "all_proxy",
        ] {
            assert!(web::operator_only(key), "{key}");
        }
        assert!(!web::operator_only("HARNESS_MODEL"));
        assert!(!web::operator_only("OPENAI_API_KEY"));
    }

    #[test]
    fn default_cli_uses_responses_dialect_for_gpt_6_models() {
        let endpoint = endpoint(&["harness", "--model", "gpt-6.2-sol"]);
        assert!(endpoint.is_builtin());
        assert_eq!(
            endpoint.dialect_for(&endpoint.model),
            OpenAiDialectKind::OpenaiResponses
        );
    }

    #[test]
    fn cli_parses_reasoning_effort_and_explicit_dialect() {
        let args = [
            "harness",
            "--model",
            "gpt-6.2-sol",
            "--reasoning-effort",
            "high",
            "--dialect",
            "openai-chat",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        let endpoint = endpoint(&args);
        assert_eq!(
            endpoint.dialect_for(&endpoint.model),
            OpenAiDialectKind::OpenaiChat
        );
        assert_eq!(
            cli.reasoning_effort.map(ReasoningEffort::from),
            Some(ReasoningEffort::High)
        );
    }
}
