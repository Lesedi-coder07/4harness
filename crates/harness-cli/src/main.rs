//! `4harness` — Single-binary Enterprise Agent CLI, interactive TUI, and HTTP+SSE daemon.

mod tui;
mod web;

use std::io::{self, BufRead, IsTerminal, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use harness_core::{EngineConfig, HarnessEngine, TurnOutcome};
use harness_policy::{EnterprisePolicyEngine, NetworkAccess, PolicyConfig, SecretRedactor};
use harness_proto::{
    ApprovalRequest, PolicyDecision, ReasoningEffort, ToolSource, TurnStreamEvent,
};
use harness_providers::{
    AuthStrategy, ComposedHttpProvider, DynamicBearerAuth, ModelProvider, OpenAiDialectKind,
};
use harness_sandbox::{select_sandbox, SandboxMode, SeatbeltSandbox};
use harness_storage::{EventStore, SqliteEventStore};
use tokio::sync::mpsc;

const CYAN: &str = "\x1b[36m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliDialect {
    OpenaiChat,
    OpenaiResponses,
}

impl From<CliDialect> for OpenAiDialectKind {
    fn from(d: CliDialect) -> Self {
        match d {
            CliDialect::OpenaiChat => OpenAiDialectKind::OpenaiChat,
            CliDialect::OpenaiResponses => OpenAiDialectKind::OpenaiResponses,
        }
    }
}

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
    /// OpenAI API key (defaults to `OPENAI_API_KEY` env var or `.env`).
    #[arg(long, env = "OPENAI_API_KEY", hide_env_values = true, global = true)]
    api_key: Option<String>,

    /// Model ID on OpenAI or compatible gateway.
    #[arg(
        short,
        long,
        env = "HARNESS_MODEL",
        default_value = "gpt-6.2-sol",
        global = true
    )]
    model: String,

    /// OpenAI wire dialect (`openai-responses` for /v1/responses or `openai-chat` for /v1/chat/completions).
    /// Defaults automatically to `openai-responses` on OpenAI and for reasoning models (`gpt-5+`, `gpt-6+`, `o3`, `o4`, `codex`).
    #[arg(long, env = "HARNESS_OPENAI_DIALECT", value_enum, global = true)]
    dialect: Option<CliDialect>,

    /// Optional reasoning effort tier (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`).
    #[arg(long, env = "HARNESS_REASONING_EFFORT", value_enum, global = true)]
    reasoning_effort: Option<CliReasoningEffort>,

    /// Override provider base URL (defaults to `https://api.openai.com/v1`).
    #[arg(long, env = "OPENAI_BASE_URL", global = true)]
    base_url: Option<String>,

    /// Target workspace directory (defaults to current directory).
    #[arg(short, long, global = true)]
    workspace: Option<PathBuf>,

    /// SQLite event-store path (defaults to `<workspace>/.harness/state.db`).
    #[arg(long, env = "HARNESS_DB_PATH", global = true)]
    db: Option<PathBuf>,

    /// OS command sandbox driver (`auto`, `seatbelt`, or `scoped`).
    #[arg(long, value_enum, default_value_t = CliSandbox::Auto, global = true)]
    sandbox: CliSandbox,

    #[command(flatten)]
    web: web::WebArgs,

    /// Automatically approve human-in-the-loop prompts (for non-interactive CI runs).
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

    /// Start the headless HTTP + SSE daemon and remote worker coordinator.
    Serve {
        /// Socket address to bind.
        #[arg(long, env = "HARNESS_BIND", default_value = "127.0.0.1:4800")]
        bind: SocketAddr,
    },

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

#[tokio::main]
async fn main() -> Result<()> {
    load_env_files();
    let cli = Cli::parse();
    let use_tui = !cli.plain
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && match &cli.command {
            None => cli.prompt.is_none(),
            Some(command) => matches!(command, Commands::Chat { .. }),
        };
    // Log lines would corrupt the TUI's repainted region, so it runs without a subscriber.
    if !use_tui {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
            )
            .with_target(false)
            .init();
    }

    let workspace = resolve_workspace(cli.workspace.as_deref())?;
    let db_path = cli
        .db
        .clone()
        .unwrap_or_else(|| workspace.join(".harness").join("state.db"));

    if use_tui {
        let session = match &cli.command {
            Some(Commands::Chat { session }) => session.clone(),
            _ => None,
        };
        return run_tui(&cli, workspace, db_path, session).await;
    }

    match (&cli.command, &cli.prompt) {
        (Some(Commands::Tools { json }), _) => {
            let auth = Arc::new(DynamicBearerAuth::new(None, "OPENAI_API_KEY"));
            let policy = cli.web.policy()?;
            let base_url = cli.base_url.as_deref();
            let reg = cli.web.build_tools(&policy, auth, base_url, &cli.model)?;
            let defs = reg.definitions();
            if *json {
                println!("{}", serde_json::to_string_pretty(&defs)?);
            } else {
                println!("{BOLD}Built-in Native Rust Tools ({}):{RESET}", defs.len());
                for d in defs {
                    println!("  {CYAN}{:<14}{RESET} {}", d.name, d.description);
                }
            }
            return Ok(());
        }
        (Some(Commands::Doctor), _) => {
            run_doctor(&cli, &workspace, &db_path)?;
            return Ok(());
        }
        (Some(Commands::Sessions { action }), _) => {
            let store = SqliteEventStore::open(&db_path)?;
            run_session_command(&store, action).await?;
            return Ok(());
        }
        (Some(Commands::Serve { bind }), _) => {
            let (engine, _) = build_live_engine(&cli, &db_path)?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            println!(
                "{BOLD}{GREEN}⚡ 4Harness daemon listening on http://{bind}{RESET}\n  \
                 {DIM}Model:{RESET}     {}\n  \
                 {DIM}Sandbox:{RESET}   {}\n  \
                 {DIM}Workspace:{RESET} {}\n  \
                 {DIM}Store:{RESET}     {}",
                engine.provider().default_model(),
                engine.sandbox_driver_name(),
                workspace.display(),
                db_path.display()
            );
            harness_server::serve(listener, engine, workspace).await?;
            return Ok(());
        }
        (Some(Commands::Run { prompt, session }), _) => {
            let (engine, _) = build_live_engine(&cli, &db_path)?;
            let session_id = match session {
                Some(id) => id.clone(),
                None => {
                    engine
                        .create_session(&workspace, Some(&cli.model), None)
                        .await?
                }
            };
            execute_interactive_turn(&engine, &session_id, prompt, cli.yes).await?;
            return Ok(());
        }
        (Some(Commands::Chat { session }), _) => {
            let (engine, provider) = build_live_engine(&cli, &db_path)?;
            let session_id = match session {
                Some(id) => id.clone(),
                None => {
                    engine
                        .create_session(&workspace, Some(&cli.model), None)
                        .await?
                }
            };
            run_repl(&cli, &engine, &provider, &db_path, &session_id).await?;
            return Ok(());
        }
        (None, Some(direct_prompt)) => {
            let (engine, _) = build_live_engine(&cli, &db_path)?;
            let session_id = engine
                .create_session(&workspace, Some(&cli.model), None)
                .await?;
            execute_interactive_turn(&engine, &session_id, direct_prompt, cli.yes).await?;
            return Ok(());
        }
        (None, None) => {
            let (engine, provider) = build_live_engine(&cli, &db_path)?;
            let session_id = engine
                .create_session(&workspace, Some(&cli.model), None)
                .await?;
            run_repl(&cli, &engine, &provider, &db_path, &session_id).await?;
            return Ok(());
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
/// Network policy and the API base URL are never read from a project; see `web::operator_only`.
fn load_env_files() {
    if let Ok(vars) = dotenvy::dotenv_iter() {
        for (key, value) in vars.map_while(Result::ok) {
            if web::operator_only(&key) {
                eprintln!("{YELLOW}Ignoring {key} from the project .env; set it in your shell or global config{RESET}");
            } else if std::env::var_os(&key).is_none() {
                std::env::set_var(&key, value);
            }
        }
    }
    if let Some(global) = global_config_dir().map(|d| d.join(".env")) {
        if global.is_file() {
            let _ = dotenvy::from_path(&global);
        }
    }
}

fn resolve_workspace(explicit: Option<&Path>) -> Result<PathBuf> {
    let raw = match explicit {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("failed to read current working directory")?,
    };
    Ok(std::fs::canonicalize(&raw).unwrap_or(raw))
}

fn resolve_dialect(cli: &Cli) -> OpenAiDialectKind {
    if let Some(d) = cli.dialect {
        return d.into();
    }
    let env_base = std::env::var("OPENAI_BASE_URL").ok();
    let base_url = cli.base_url.as_deref().or(env_base.as_deref());
    OpenAiDialectKind::auto_for_endpoint(&cli.model, base_url)
}

type LiveEngine = (Arc<HarnessEngine>, Arc<ComposedHttpProvider>);

fn build_live_engine(cli: &Cli, db_path: &Path) -> Result<LiveEngine> {
    let dialect = resolve_dialect(cli);
    let provider = Arc::new(match &cli.api_key {
        Some(key) => {
            ComposedHttpProvider::openai_from_key(key, &cli.model, dialect, cli.base_url.clone())?
        }
        None => ComposedHttpProvider::openai_from_env(&cli.model, dialect, cli.base_url.clone())?,
    });

    let auth = Arc::new(DynamicBearerAuth::new(
        cli.api_key.clone(),
        "OPENAI_API_KEY",
    ));
    let engine = assemble_engine(cli, db_path, provider.clone(), auth)?;
    Ok((engine, provider))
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
    db_path: &Path,
    provider: Arc<dyn ModelProvider>,
    auth: Arc<dyn AuthStrategy>,
) -> Result<Arc<HarnessEngine>> {
    let store = Arc::new(SqliteEventStore::open(db_path)?);
    let sandbox = select_sandbox(cli.sandbox.into());
    let bash_network = bash_network(cli);
    let web_policy = cli.web.policy()?;
    let tools = cli
        .web
        .build_tools(&web_policy, auth, cli.base_url.as_deref(), &cli.model)?;
    let policy = EnterprisePolicyEngine::new(PolicyConfig {
        bash_network,
        bash_network_enforced: sandbox.enforces_network_isolation(),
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

/// Launch the terminal UI. It starts without an API key; `/key` can supply one.
async fn run_tui(
    cli: &Cli,
    workspace: PathBuf,
    db_path: PathBuf,
    session: Option<String>,
) -> Result<()> {
    let auth = Arc::new(DynamicBearerAuth::new(
        cli.api_key.clone(),
        "OPENAI_API_KEY",
    ));
    let provider = Arc::new(ComposedHttpProvider::openai_dynamic(
        auth.clone(),
        &cli.model,
        resolve_dialect(cli),
        cli.base_url.clone(),
    )?);
    let engine = assemble_engine(cli, &db_path, provider.clone(), auth.clone())?;
    let resumed = session.is_some();
    let session_id = match session {
        Some(id) => id,
        None => {
            engine
                .create_session(&workspace, Some(&cli.model), None)
                .await?
        }
    };
    tui::run(tui::TuiOptions {
        engine,
        provider,
        auth,
        session_id,
        resumed,
        workspace,
        db_path,
        base_url: cli.base_url.clone(),
        pinned_dialect: cli.dialect.map(Into::into),
        auto_approve: cli.yes,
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
    engine: &HarnessEngine,
    provider: &ComposedHttpProvider,
    db_path: &Path,
    session_id: &str,
) -> Result<()> {
    let summary = engine.get_session(session_id).await?;
    let workspace = summary.workspace_root.clone();
    let mut model = summary.model;
    sync_dialect(cli, provider, &model).await;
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
                        sync_dialect(cli, provider, &model).await;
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
                    println!("  {CYAN}{:<16}{RESET} {DIM}[{badge}]{RESET} {}", t.name, t.description);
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

/// Keep the wire dialect matched to the model unless the operator pinned one.
async fn sync_dialect(cli: &Cli, provider: &ComposedHttpProvider, model: &str) {
    let kind = cli
        .dialect
        .map(Into::into)
        .unwrap_or_else(|| OpenAiDialectKind::auto_for_endpoint(model, cli.base_url.as_deref()));
    provider.set_dialect_kind(kind).await;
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

fn run_doctor(cli: &Cli, workspace: &Path, db_path: &Path) -> Result<()> {
    println!("{BOLD}4Harness Environment Doctor{RESET}");
    let key_opt = cli
        .api_key
        .clone()
        .or_else(|| std::env::var("OPENAI_API_KEY").ok());

    match key_opt {
        Some(k) if !k.trim().is_empty() => {
            let trimmed = k.trim();
            let masked = if trimmed.len() > 10 {
                format!("{}...{}", &trimmed[..6], &trimmed[trimmed.len() - 4..])
            } else {
                "[set]".into()
            };
            println!("  {GREEN}✓{RESET} OPENAI_API_KEY:  configured ({masked})");
        }
        _ => {
            println!(
                "  {YELLOW}!{RESET} OPENAI_API_KEY:  not set (export OPENAI_API_KEY=sk-..., create `.env`, or add it to {})",
                global_config_dir()
                    .map(|d| d.join(".env").display().to_string())
                    .unwrap_or_else(|| "~/.config/harness/.env".into())
            );
        }
    }

    let dialect = resolve_dialect(cli);
    let effort_label = cli
        .reasoning_effort
        .map(|e| format!(", reasoning_effort={}", ReasoningEffort::from(e).as_str()))
        .unwrap_or_default();
    println!(
        "  {GREEN}✓{RESET} Model & Dialect: {} ({dialect:?}{effort_label})",
        cli.model
    );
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let auth = Arc::new(DynamicBearerAuth::new(None, "OPENAI_API_KEY"));
            let policy = cli.web.policy().unwrap();
            let base_url = cli.base_url.as_deref();
            let reg = cli.web.build_tools(&policy, auth, base_url, "m").unwrap();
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
            "HARNESS_BASH_NETWORK",
            "HARNESS_HOME",
            "OPENAI_BASE_URL",
        ] {
            assert!(web::operator_only(key), "{key}");
        }
        assert!(!web::operator_only("HARNESS_MODEL"));
        assert!(!web::operator_only("OPENAI_API_KEY"));
    }

    #[test]
    fn default_cli_uses_responses_dialect_for_gpt_6_models() {
        let cli = Cli::try_parse_from(["harness"]).unwrap();
        assert_eq!(cli.model, "gpt-6.2-sol");
        assert_eq!(resolve_dialect(&cli), OpenAiDialectKind::OpenaiResponses);
    }

    #[test]
    fn cli_parses_reasoning_effort_and_explicit_dialect() {
        let cli = Cli::try_parse_from([
            "harness",
            "--model",
            "gpt-6.2-sol",
            "--reasoning-effort",
            "high",
            "--dialect",
            "openai-responses",
        ])
        .unwrap();
        assert_eq!(resolve_dialect(&cli), OpenAiDialectKind::OpenaiResponses);
        assert_eq!(
            cli.reasoning_effort.map(ReasoningEffort::from),
            Some(ReasoningEffort::High)
        );
    }
}
