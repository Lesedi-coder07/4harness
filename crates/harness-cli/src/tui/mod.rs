//! Interactive terminal UI. Everything hangs off one vertical line: a gutter
//! names who or what acted, the line runs through the turn, and a status strip
//! above the prompt shows the current state.

mod editor;
mod picker;
mod screen;
mod text;

use std::collections::{HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::{
    event::{
        DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEvent,
        KeyEventKind, KeyModifiers, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute, terminal,
};
use futures_util::StreamExt;
use harness_core::{EngineError, HarnessEngine, TurnOutcome};
use harness_policy::CAN_RUN_ANYTHING;
use harness_proto::{
    ApprovalRequest, PolicyDecision, ReasoningEffort, SessionEvent, TokenUsage, ToolCall,
    ToolResult, ToolSource, TurnStreamEvent, MCP_TOOL_PREFIX,
};
use harness_providers::{ComposedHttpProvider, ProviderError};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::endpoint::{Credentials, Endpoint};

use self::editor::Editor;
use self::picker::Picker;
use self::screen::Screen;
use self::text::*;

const COMMANDS: &[(&str, &str)] = &[
    ("/help", "Show commands and key bindings"),
    ("/model", "Pick a model, or /model <name>"),
    ("/effort", "Set reasoning effort: none…xhigh, or default"),
    ("/key", "Set the endpoint's API key for this run"),
    ("/tools", "List available tools"),
    ("/session", "Show session details"),
    ("/verify", "Verify the session's hash chain"),
    ("/events", "List persisted session events"),
    ("/new", "Clear the screen and start a new session"),
    ("/quit", "Exit"),
];

/// Columns taken by the gutter label and the line beside it.
const GUTTER: usize = 9;

pub struct TuiOptions {
    pub engine: Arc<HarnessEngine>,
    pub provider: Arc<ComposedHttpProvider>,
    pub endpoint: Endpoint,
    pub session_id: String,
    pub resumed: bool,
    pub workspace: PathBuf,
    pub db_path: PathBuf,
    pub auto_approve: bool,
    pub mcp_servers: Vec<String>,
    /// Reports servers that could not be used.
    pub mcp_problems: mpsc::UnboundedReceiver<String>,
}

type TurnHandle = JoinHandle<Result<TurnOutcome, EngineError>>;

struct Turn {
    handle: TurnHandle,
    events: mpsc::UnboundedReceiver<TurnStreamEvent>,
    started: Instant,
}

type ModelsHandle = JoinHandle<Result<Vec<String>, ProviderError>>;

/// State of the `/model` selector.
enum ModelMenu {
    Loading(ModelsHandle),
    Open(Picker),
}

struct App {
    model_menu: Option<ModelMenu>,
    opts: TuiOptions,
    model: String,
    screen: Screen,
    editor: Editor,
    /// Finished lines waiting to be written to scrollback.
    out: Vec<String>,
    turn: Option<Turn>,
    queued: VecDeque<String>,
    /// Pending approval and the highlighted choice.
    approval: Option<(ApprovalRequest, usize)>,
    /// Session-wide grants, by tool and policy reason. Keying on the reason keeps an approval
    /// for one website or one kind of command from covering every other.
    allowed: HashSet<(String, String)>,
    calls: Vec<ToolCall>,
    partial: String,
    thinking: String,
    markdown: Markdown,
    in_reply: bool,
    tokens: u64,
    frame: usize,
    menu: usize,
    quit_armed: Option<Instant>,
    quit: bool,
}

/// Restores the terminal even if the UI returns early.
struct RawGuard;

impl RawGuard {
    fn enter() -> Result<Self> {
        terminal::enable_raw_mode()?;
        let guard = Self;
        execute!(io::stdout(), EnableBracketedPaste)?;
        if terminal::supports_keyboard_enhancement().unwrap_or(false) {
            execute!(
                io::stdout(),
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
        }
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            Self::restore();
            hook(info);
        }));
        Ok(guard)
    }

    fn restore() {
        let _ = execute!(
            io::stdout(),
            PopKeyboardEnhancementFlags,
            DisableBracketedPaste
        );
        let _ = terminal::disable_raw_mode();
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        Self::restore();
    }
}

pub async fn run(opts: TuiOptions) -> Result<()> {
    let model = opts.engine.get_session(&opts.session_id).await?.model;
    let mut app = App {
        opts,
        model,
        model_menu: None,
        screen: Screen::default(),
        editor: Editor::default(),
        out: Vec::new(),
        turn: None,
        queued: VecDeque::new(),
        approval: None,
        allowed: HashSet::new(),
        calls: Vec::new(),
        partial: String::new(),
        thinking: String::new(),
        markdown: Markdown::default(),
        in_reply: false,
        tokens: 0,
        frame: 0,
        menu: 0,
        quit_armed: None,
        quit: false,
    };
    app.sync_dialect().await;
    app.banner();
    if app.opts.resumed {
        app.replay().await?;
    }

    let _raw = RawGuard::enter()?;
    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));

    while !app.quit {
        app.draw()?;
        tokio::select! {
            event = input.next() => match event {
                Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => {
                    app.key(key).await?;
                }
                Some(Ok(Event::Paste(text))) if app.model_menu.is_some() => {
                    if let Some(ModelMenu::Open(picker)) = &mut app.model_menu {
                        picker.push(&text);
                    }
                }
                Some(Ok(Event::Paste(text))) if app.approval.is_none() => {
                    app.editor.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                }
                Some(Ok(_)) => {}
                Some(Err(err)) => return Err(err.into()),
                None => break,
            },
            event = next_event(&mut app.turn) => match event {
                Some(event) => {
                    app.stream(event);
                    // Drain the backlog so fast streams repaint once, not per token.
                    while let Some(more) = app.turn.as_mut().and_then(|t| t.events.try_recv().ok()) {
                        app.stream(more);
                    }
                }
                None => app.finish_turn().await,
            },
            models = next_models(&mut app.model_menu) => app.models_loaded(models),
            Some(problem) = app.opts.mcp_problems.recv() => {
                app.note("mcp", YELLOW, &problem, YELLOW);
            }
            _ = tick.tick() => app.frame += 1,
        }
    }

    if let Some(turn) = app.turn.take() {
        turn.handle.abort();
    }
    app.screen.draw(&app.out, &[], (0, 0))?;
    app.screen.close()?;
    Ok(())
}

/// Resolves to `None` once the turn's event channel closes.
async fn next_event(turn: &mut Option<Turn>) -> Option<TurnStreamEvent> {
    match turn {
        Some(t) => t.events.recv().await,
        None => std::future::pending().await,
    }
}

/// Resolves once the model list requested by `/model` arrives.
async fn next_models(menu: &mut Option<ModelMenu>) -> Result<Vec<String>, String> {
    match menu {
        Some(ModelMenu::Loading(handle)) => match handle.await {
            Ok(result) => result.map_err(|err| err.to_string()),
            Err(err) => Err(err.to_string()),
        },
        _ => std::future::pending().await,
    }
}

impl App {
    fn width(&self) -> usize {
        Screen::size().0 - 1
    }

    /// Finished rows for `text` beside the line, labelled on the first row.
    fn note(&mut self, label: &str, label_style: &'static str, text: &str, style: &'static str) {
        let max = self.width();
        let mut first = lead(label, label_style);
        for line in sanitize(text).lines() {
            self.out
                .extend(wrap(&[span(line, style)], max, &first, &lead("", PLAIN)));
            first = lead("", PLAIN);
        }
    }

    /// Unlabelled rows continuing the block above.
    fn detail(&mut self, text: &str, style: &'static str) {
        self.note("", PLAIN, text, style);
    }

    /// An empty stretch of line between two blocks of the same turn.
    fn gap(&mut self) {
        self.out.push(paint(&[span(GAP, DIM)]));
    }

    fn banner(&mut self) {
        self.out.push(String::new());
        self.out.push(paint(&[
            span("  ", PLAIN),
            span(" 4H ", FILL),
            span("   4Harness ", BOLD),
            span(env!("CARGO_PKG_VERSION"), DIM),
        ]));
        self.gap();
        let mut model = format!("{} · {}", self.model, self.effort_label());
        if !self.opts.endpoint.is_builtin() {
            model.push_str(&format!(" · {}", self.opts.endpoint.name));
        }
        self.note("model", DIM, &model, PLAIN);
        let guard = self.opts.engine.sandbox_driver_name().to_string();
        self.note("guard", DIM, &guard, PLAIN);
        let root = self.opts.workspace.display().to_string();
        self.note("root", DIM, &root, PLAIN);
        if !self.opts.mcp_servers.is_empty() {
            let servers = self.opts.mcp_servers.join(", ");
            self.note("mcp", DIM, &servers, PLAIN);
        }
        if self.opts.endpoint.key().is_some_and(|key| !key.has_token()) {
            self.note("key", YELLOW, "not set, add one with /key", YELLOW);
        }
        if self.opts.auto_approve {
            self.note("gate", YELLOW, "open: --yes approves every action", YELLOW);
        }
    }

    fn user_block(&mut self, prompt: &str) {
        self.out.push(String::new());
        self.note("you", BOLD, prompt, BOLD);
    }

    fn reply_line(&mut self, line: &str) {
        if !self.in_reply && line.trim().is_empty() {
            return;
        }
        let first = if self.in_reply {
            lead("", PLAIN)
        } else {
            self.gap();
            lead("4h", ACCENT_BOLD)
        };
        self.in_reply = true;
        let max = self.width();
        let rows = self.markdown.line(line, max, &first, &lead("", PLAIN));
        self.out.extend(rows);
    }

    fn flush_reply(&mut self) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.reply_line(&line);
        }
        self.in_reply = false;
        self.markdown = Markdown::default();
    }

    fn tool_card(&mut self, result: &ToolResult) {
        let call = self
            .calls
            .iter()
            .position(|c| c.id == result.tool_call_id)
            .map(|i| self.calls.remove(i));
        let args = call.as_ref().map(summarize_args).unwrap_or_default();
        let max = self.width();
        let (label, named) = tool_label(&result.name);
        let mut title = Vec::new();
        if !named {
            title.push(span(format!("{} ", sanitize(&result.name)), BOLD));
        }
        title.push(span(truncate(&args, max * 2), PLAIN));
        if let Some(diff) = &result.diff {
            let count = |mark: char, header: &str| {
                diff.lines()
                    .filter(|l| l.starts_with(mark) && !l.starts_with(header))
                    .count()
            };
            title.push(span(format!("  +{}", count('+', "+++")), GREEN));
            title.push(span(format!(" -{}", count('-', "---")), RED));
        }
        if result.is_error {
            title.push(span("  failed", RED));
        }
        let style = if result.is_error { RED } else { ACCENT };
        self.gap();
        self.out
            .extend(wrap(&title, max, &lead(label, style), &lead("", PLAIN)));

        let output = sanitize(&result.output);
        let lines: Vec<&str> = output.lines().collect();
        if let Some(diff) = &result.diff {
            self.diff(diff);
        } else {
            let shown = 4;
            let mut body: Vec<String> = lines
                .iter()
                .take(shown)
                .map(|l| truncate(l, max.saturating_sub(GUTTER)))
                .collect();
            if lines.len() > shown {
                let more = lines.len() - shown;
                let noun = if more == 1 { "line" } else { "lines" };
                body.push(format!("{more} more {noun}"));
            }
            if body.is_empty() {
                body.push("no output".into());
            }
            let style = if result.is_error { RED } else { DIM };
            self.detail(&body.join("\n"), style);
        }
        if result.redactions_applied > 0 {
            self.detail(
                &format!("{} secret(s) redacted", result.redactions_applied),
                YELLOW,
            );
        }
    }

    fn diff(&mut self, diff: &str) {
        let max = self.width().saturating_sub(GUTTER);
        let lines: Vec<String> = sanitize(diff)
            .lines()
            .filter(|l| !l.starts_with("+++") && !l.starts_with("---"))
            .map(String::from)
            .collect();
        for line in lines.iter().take(30) {
            let style = match line.chars().next() {
                Some('+') => GREEN,
                Some('-') => RED,
                Some('@') => CODE,
                _ => DIM,
            };
            let mut row = lead("", PLAIN).to_vec();
            row.push(span(truncate(line, max), style));
            self.out.push(paint(&row));
        }
        if lines.len() > 30 {
            self.detail(&format!("{} more diff lines", lines.len() - 30), DIM);
        }
    }

    fn stream(&mut self, event: TurnStreamEvent) {
        match event {
            TurnStreamEvent::ReasoningDelta { delta } => {
                self.thinking.push_str(&delta);
                if self.thinking.len() > 4096 {
                    let mut cut = self.thinking.len() - 2048;
                    while !self.thinking.is_char_boundary(cut) {
                        cut += 1;
                    }
                    self.thinking.drain(..cut);
                }
            }
            TurnStreamEvent::TextDelta { delta } => {
                self.thinking.clear();
                self.partial.push_str(&delta);
                while let Some(end) = self.partial.find('\n') {
                    let line: String = self.partial.drain(..=end).collect();
                    self.reply_line(line.trim_end_matches('\n'));
                }
            }
            TurnStreamEvent::ToolCallReady { tool_call } => {
                self.flush_reply();
                self.thinking.clear();
                self.calls.push(tool_call);
            }
            TurnStreamEvent::PolicyEvaluated {
                tool_name,
                decision: PolicyDecision::Deny { reason },
                ..
            } => {
                self.gap();
                self.note("block", RED, &format!("{tool_name}: {reason}"), RED);
            }
            TurnStreamEvent::ToolExecutionCompleted { result } => self.tool_card(&result),
            TurnStreamEvent::UsageUpdated { usage } => self.tokens += usage.total_tokens,
            // Errors are reported once, from the turn's return value.
            _ => {}
        }
    }

    fn spawn_turn<F>(&mut self, start: F)
    where
        F: FnOnce(Arc<HarnessEngine>, String, mpsc::UnboundedSender<TurnStreamEvent>) -> TurnHandle,
    {
        let (tx, events) = mpsc::unbounded_channel();
        let handle = start(self.opts.engine.clone(), self.opts.session_id.clone(), tx);
        self.turn = Some(Turn {
            handle,
            events,
            started: Instant::now(),
        });
    }

    fn submit_prompt(&mut self, prompt: String) {
        self.user_block(&prompt);
        self.spawn_turn(|engine, session, tx| {
            tokio::spawn(async move { engine.run_turn(&session, &prompt, Some(tx)).await })
        });
    }

    fn resolve(&mut self, approval: ApprovalRequest, approved: bool) {
        // The rejected or approved call still needs its arguments for its card.
        if !self.calls.iter().any(|c| c.id == approval.tool_call.id) {
            self.calls.push(approval.tool_call.clone());
        }
        self.spawn_turn(|engine, session, tx| {
            tokio::spawn(async move {
                engine
                    .resolve_approval(
                        &session,
                        &approval.approval_id,
                        approved,
                        "local-cli-operator",
                        None,
                        Some(tx),
                    )
                    .await
            })
        });
    }

    async fn finish_turn(&mut self) {
        let Some(turn) = self.turn.take() else { return };
        let outcome = turn.handle.await;
        self.flush_reply();
        self.thinking.clear();
        match outcome {
            Ok(Ok(TurnOutcome::PausedForApproval { approval, .. })) => {
                if self.opts.auto_approve || self.allowed.contains(&grant_key(&approval)) {
                    self.resolve(approval, true);
                } else {
                    self.show_approval(&approval);
                    self.approval = Some((approval, 0));
                }
                return;
            }
            Ok(Ok(TurnOutcome::Completed { usage, .. })) => self.usage_line(turn.started, &usage),
            Ok(Err(err)) => {
                self.gap();
                self.note("error", RED, &err.to_string(), RED);
            }
            Err(err) => self.note("error", RED, &format!("turn task failed: {err}"), RED),
        }
        self.calls.clear();
        if let Some(next) = self.queued.pop_front() {
            self.submit_prompt(next);
        }
    }

    /// Ties off the turn's line with what it cost.
    fn usage_line(&mut self, started: Instant, usage: &TokenUsage) {
        self.gap();
        let text = format!(
            "{}s · {} in, {} cached · {} out",
            started.elapsed().as_secs(),
            usage.input_tokens,
            usage.cached_input_tokens,
            usage.output_tokens
        );
        let row = [span("       ┴ ", DIM), span(text, DIM)];
        self.out.extend(wrap(&row, self.width(), &[], &[]));
    }

    /// Print the complete request to scrollback so nothing being approved is hidden.
    fn show_approval(&mut self, approval: &ApprovalRequest) {
        self.gap();
        let title = format!("{} needs your approval", approval.tool_call.name);
        self.note("gate", YELLOW, &title, BOLD);
        self.detail(&approval.reason, YELLOW);
        let args = match approval.tool_call.parse_arguments() {
            Ok(serde_json::Value::Object(map)) => map
                .iter()
                .map(|(k, v)| match v.as_str() {
                    Some(s) => format!("{k}: {s}"),
                    None => format!("{k}: {v}"),
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => approval.tool_call.arguments.clone(),
        };
        self.detail(&args, PLAIN);
    }

    async fn key(&mut self, key: KeyEvent) -> Result<()> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if self.model_menu.is_some() {
                self.close_model_menu();
            } else if self.turn.is_some() || self.approval.is_some() {
                self.interrupt();
            } else if !self.editor.is_empty() {
                self.editor.clear();
            } else if self
                .quit_armed
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                self.quit = true;
            } else {
                self.quit_armed = Some(Instant::now());
            }
            return Ok(());
        }
        self.quit_armed = None;

        if self.approval.is_some() {
            self.approval_key(key.code);
            return Ok(());
        }

        if self.model_menu.is_some() {
            return self.model_key(key).await;
        }

        let matches = self.menu_matches();
        match key.code {
            KeyCode::Char('d') if ctrl && self.editor.is_empty() => self.quit = true,
            KeyCode::Char('l') if ctrl => self.screen.clear_all()?,
            KeyCode::Esc if self.turn.is_some() => self.interrupt(),
            KeyCode::Esc => self.editor.clear(),
            KeyCode::Up if !matches.is_empty() => {
                self.menu = (self.menu + matches.len() - 1) % matches.len();
            }
            KeyCode::Down if !matches.is_empty() => self.menu = (self.menu + 1) % matches.len(),
            KeyCode::Tab if !matches.is_empty() => {
                let name = matches[self.menu.min(matches.len() - 1)].0;
                self.editor.set(&format!("{name} "));
            }
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                self.editor.insert("\n");
            }
            KeyCode::Enter => {
                if self.editor.text().ends_with('\\') {
                    self.editor
                        .key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
                    self.editor.insert("\n");
                } else {
                    if let Some(m) = matches.get(self.menu.min(matches.len().saturating_sub(1))) {
                        self.editor.set(m.0);
                    }
                    self.submit().await?;
                }
            }
            _ => {
                self.editor.key(key);
                self.menu = 0;
            }
        }
        Ok(())
    }

    fn open_model_menu(&mut self) {
        let provider = self.opts.provider.clone();
        let handle = tokio::spawn(async move { provider.list_models().await });
        self.model_menu = Some(ModelMenu::Loading(handle));
    }

    fn close_model_menu(&mut self) {
        if let Some(ModelMenu::Loading(handle)) = self.model_menu.take() {
            handle.abort();
        }
        self.detail(&format!("still on {}", self.model), DIM);
    }

    fn models_loaded(&mut self, models: Result<Vec<String>, String>) {
        match models {
            Ok(models) if !models.is_empty() => {
                self.model_menu = Some(ModelMenu::Open(Picker::new(models, &self.model)));
            }
            other => {
                self.model_menu = None;
                let why = other.err().unwrap_or_else(|| "none returned".into());
                let msg = format!(
                    "Could not list models: {why}\nCurrent model is {}. Switch with /model <name>",
                    self.model
                );
                self.detail(&sanitize(&msg), RED);
            }
        }
    }

    async fn model_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.code == KeyCode::Esc {
            self.close_model_menu();
            return Ok(());
        }
        let Some(ModelMenu::Open(picker)) = &mut self.model_menu else {
            return Ok(());
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up => picker.up(),
            KeyCode::Down | KeyCode::Tab => picker.down(),
            KeyCode::Backspace => picker.backspace(),
            KeyCode::Char(c) if !ctrl => picker.push(&c.to_string()),
            KeyCode::Enter => {
                if let Some(model) = picker.choice() {
                    self.model_menu = None;
                    self.set_model(&model).await;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn set_model(&mut self, model: &str) {
        let store = self.opts.engine.store().clone();
        match store
            .update_session_model(&self.opts.session_id, model)
            .await
        {
            Ok(()) => {
                self.model = model.to_string();
                self.sync_dialect().await;
                self.detail(&sanitize(&format!("now on {model}")), PLAIN);
            }
            Err(err) => self.detail(&err.to_string(), RED),
        }
    }

    fn approval_key(&mut self, code: KeyCode) {
        let Some((_, choice)) = &mut self.approval else {
            return;
        };
        let picked = match code {
            KeyCode::Up | KeyCode::Left | KeyCode::BackTab => {
                *choice = (*choice + 2) % 3;
                return;
            }
            KeyCode::Down | KeyCode::Right | KeyCode::Tab => {
                *choice = (*choice + 1) % 3;
                return;
            }
            KeyCode::Enter => *choice,
            KeyCode::Char('1' | 'y') => 0,
            KeyCode::Char('2' | 'a') => 1,
            KeyCode::Char('3' | 'n') | KeyCode::Esc => 2,
            _ => return,
        };
        let Some((approval, _)) = self.approval.take() else {
            return;
        };
        if picked == 1 {
            self.allowed.insert(grant_key(&approval));
        }
        // The options disappear, so leave the decision on record.
        let (decision, style) = match picked {
            0 => ("allowed once", GREEN),
            1 => ("allowed for this reason, this session", GREEN),
            _ => ("denied", RED),
        };
        self.detail(decision, style);
        self.resolve(approval, picked != 2);
    }

    fn interrupt(&mut self) {
        if let Some((approval, _)) = self.approval.take() {
            // Ctrl+C at the gate rejects the call.
            self.detail("denied", RED);
            self.resolve(approval, false);
            return;
        }
        if let Some(turn) = self.turn.take() {
            turn.handle.abort();
            self.flush_reply();
            self.thinking.clear();
            self.calls.clear();
            self.queued.clear();
            self.gap();
            self.note("stop", RED, "turn stopped", RED);
        }
    }

    fn menu_matches(&self) -> Vec<(&'static str, &'static str)> {
        let typed = self.editor.text();
        if !typed.starts_with('/') || typed.contains(char::is_whitespace) {
            return Vec::new();
        }
        COMMANDS
            .iter()
            .copied()
            .filter(|(name, _)| name.starts_with(&typed))
            .collect()
    }

    async fn submit(&mut self) -> Result<()> {
        let typed = self.editor.text();
        if typed.trim().is_empty() {
            return Ok(());
        }
        let is_command = typed.starts_with('/');
        if self.turn.is_some() && is_command && typed.trim() != "/quit" {
            // Leave it in the box; commands could change state under the running turn.
            return Ok(());
        }
        let secret = typed.starts_with("/key");
        let input = self.editor.take(!secret).trim().to_string();
        self.menu = 0;
        if self.turn.is_some() && !is_command {
            self.queued.push_back(input);
        } else if is_command {
            self.command(&input).await?;
        } else {
            self.submit_prompt(input);
        }
        Ok(())
    }

    async fn sync_dialect(&mut self) {
        let provider = &self.opts.provider;
        self.opts.endpoint.sync_dialect(provider, &self.model).await;
    }

    fn effort_label(&self) -> String {
        match self.opts.engine.reasoning_effort() {
            Some(e) => format!("{} effort", e.as_str()),
            None => "default effort".into(),
        }
    }

    async fn command(&mut self, input: &str) -> Result<()> {
        let (name, arg) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
        let arg = arg.trim();
        if name != "/quit" && name != "/exit" {
            self.user_block(if name == "/key" { "/key" } else { input });
        }
        let engine = self.opts.engine.clone();
        let session = self.opts.session_id.clone();
        match name {
            "/quit" | "/exit" => self.quit = true,
            "/help" => {
                let mut help: Vec<String> = COMMANDS
                    .iter()
                    .map(|(n, d)| format!("{n:<10} {d}"))
                    .collect();
                help.push(String::new());
                help.push("enter send · alt+enter, ctrl+j or trailing \\ newline".into());
                help.push("↑/↓ history · esc stop · ctrl+c twice to quit".into());
                self.detail(&help.join("\n"), PLAIN);
            }
            "/model" if arg.is_empty() => self.open_model_menu(),
            "/model" => self.set_model(arg).await,
            "/effort" => {
                use ReasoningEffort as E;
                let next = match arg {
                    "default" => Some(None),
                    "" => None,
                    other => [E::None, E::Minimal, E::Low, E::Medium, E::High, E::Xhigh]
                        .into_iter()
                        .find(|e| e.as_str() == other)
                        .map(Some),
                };
                match next {
                    Some(effort) => {
                        engine.set_reasoning_effort(effort);
                        let msg = format!("Now using {}", self.effort_label());
                        self.detail(&msg, PLAIN);
                    }
                    None => {
                        let msg = format!(
                            "{} — usage: /effort none|minimal|low|medium|high|xhigh|default",
                            self.effort_label()
                        );
                        self.detail(&msg, PLAIN);
                    }
                }
            }
            "/key" => {
                let key = match &self.opts.endpoint.credentials {
                    Credentials::Key(key) => key.clone(),
                    Credentials::None => {
                        self.detail("This endpoint does not use an API key", PLAIN);
                        return Ok(());
                    }
                    Credentials::Command(program) => {
                        let msg = format!("This endpoint gets its tokens from `{program}`");
                        self.detail(&msg, PLAIN);
                        return Ok(());
                    }
                };
                if arg.is_empty() {
                    let status = match key.masked_token() {
                        Some(masked) => format!("Current key: {masked}. Replace with /key <key>"),
                        None => "No key set. Type /key <key> (input is masked)".into(),
                    };
                    self.detail(&status, PLAIN);
                    self.editor.set("/key ");
                } else {
                    match key.set_token(arg) {
                        Ok(()) => {
                            self.detail("API key set for this run (not written to disk)", GREEN)
                        }
                        Err(err) => self.detail(&err.to_string(), RED),
                    }
                }
            }
            "/tools" => {
                for t in engine.tool_definitions().await {
                    let badge = match t.source {
                        ToolSource::NativeRust => "rust",
                        ToolSource::RemoteWorker { .. } => "worker",
                        ToolSource::Mcp { .. } => "mcp",
                    };
                    let line = format!("{:<14} [{badge}] {}", t.name, t.description);
                    let line = truncate(&sanitize(&line), self.width().saturating_sub(GUTTER));
                    self.detail(&line, PLAIN);
                }
            }
            "/session" => {
                let info = format!(
                    "session:   {session}\nmodel:     {}\nendpoint:  {} ({})\nsandbox:   {}\nworkspace: {}\ndatabase:  {}",
                    self.model,
                    self.opts.endpoint.name,
                    self.opts.endpoint.base_url,
                    engine.sandbox_driver_name(),
                    self.opts.workspace.display(),
                    self.opts.db_path.display()
                );
                self.detail(&info, PLAIN);
            }
            "/verify" => match engine.store().verify_session_chain(&session).await {
                Ok(count) => self.detail(&format!("{count} hash-chained events intact"), GREEN),
                Err(err) => self.detail(&format!("integrity error: {err}"), RED),
            },
            "/events" => match engine.store().load_events(&session).await {
                Ok(events) => {
                    for e in events {
                        let kind = serde_json::to_value(&e.event)?["kind"]
                            .as_str()
                            .unwrap_or("?")
                            .to_string();
                        let line = format!("#{:<3} {} {kind}", e.seq, &e.event_hash[..8]);
                        self.detail(&line, DIM);
                    }
                }
                Err(err) => self.detail(&err.to_string(), RED),
            },
            "/new" | "/clear" => {
                match engine
                    .create_session(&self.opts.workspace, Some(&self.model), None)
                    .await
                {
                    Ok(id) => {
                        self.opts.session_id = id;
                        self.allowed.clear();
                        self.tokens = 0;
                        self.out.clear();
                        self.screen.clear_all()?;
                        self.banner();
                    }
                    Err(err) => self.detail(&err.to_string(), RED),
                }
            }
            other => {
                let msg = format!("no command {other}, see /help");
                self.detail(&msg, RED);
            }
        }
        Ok(())
    }

    /// Show the conversation so far when resuming a session.
    async fn replay(&mut self) -> Result<()> {
        let events = self
            .opts
            .engine
            .store()
            .load_events(&self.opts.session_id)
            .await?;
        for env in events {
            match env.event {
                SessionEvent::UserMessage { content, .. } => self.user_block(&content),
                SessionEvent::AssistantResponse {
                    content,
                    tool_calls,
                    ..
                } => {
                    for line in content.unwrap_or_default().lines() {
                        self.reply_line(line);
                    }
                    self.flush_reply();
                    self.calls.extend(tool_calls);
                }
                SessionEvent::ToolExecuted { result, .. } => self.tool_card(&result),
                SessionEvent::ApprovalRequested { approval } => self.show_approval(&approval),
                _ => {}
            }
        }
        self.calls.clear();
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let max = self.width();
        // Each live row is stored with its display width for resize handling.
        let mut live: Vec<(String, usize)> = Vec::new();
        let add = |live: &mut Vec<(String, usize)>, spans: &[Span]| {
            let mut used = 0;
            let mut row = Vec::new();
            for (t, style) in spans {
                let t = truncate(t, max - used);
                used += text::width(&t);
                row.push((t, *style));
            }
            live.push((paint(&row), used));
        };

        if !self.partial.is_empty() {
            let first = if self.in_reply {
                lead("", PLAIN)
            } else {
                add(&mut live, &[span(GAP, DIM)]);
                lead("4h", ACCENT_BOLD)
            };
            let partial = sanitize(&self.partial);
            for row in wrap(&[span(partial, PLAIN)], max, &first, &lead("", PLAIN)) {
                live.push((row, max));
            }
        }

        let cursor;
        if let Some((_, choice)) = &self.approval {
            add(&mut live, &[]);
            let hint = "arrows move · enter confirms";
            add(
                &mut live,
                &strip(max, &[(" GATE ", FILL_WARN)], "waiting on you", hint),
            );
            let options = [
                " y  allow once ".to_string(),
                " a  allow for this reason, this session ".to_string(),
                " n  deny ".to_string(),
            ];
            let style = |i| if i == *choice { FILL_WARN } else { PLAIN };
            let total: usize = options.iter().map(|o| text::width(o) + 1).sum();
            if GUTTER + total <= max {
                let mut row = prompt_lead("").to_vec();
                for (i, option) in options.iter().enumerate() {
                    row.push(span(option.as_str(), style(i)));
                    row.push(span(" ", PLAIN));
                }
                let before: usize = options[..*choice].iter().map(|o| text::width(o) + 1).sum();
                cursor = (live.len(), GUTTER + before + 1);
                add(&mut live, &row);
            } else {
                cursor = (live.len() + choice, GUTTER + 1);
                for (i, option) in options.iter().enumerate() {
                    let [label, line] = prompt_lead("");
                    add(&mut live, &[label, line, span(option.as_str(), style(i))]);
                }
            }
        } else if let Some(menu) = &self.model_menu {
            add(&mut live, &[]);
            let badge = [(" MODEL ", FILL)];
            match menu {
                ModelMenu::Loading(_) => {
                    let left = format!("{} fetching the list", slider(self.frame));
                    cursor = (live.len(), 0);
                    add(&mut live, &strip(max, &badge, &left, "esc cancels"));
                }
                ModelMenu::Open(picker) => {
                    let left = format!("{} available", picker.matches().len());
                    let hint = "↑/↓ move · enter picks · esc keeps current";
                    add(&mut live, &strip(max, &badge, &left, hint));
                    let filter = sanitize(&picker.filter);
                    cursor = (live.len(), GUTTER + text::width(&filter));
                    let [label, line] = prompt_lead("find");
                    let body = if filter.is_empty() {
                        span("type to narrow", DIM)
                    } else {
                        span(filter, PLAIN)
                    };
                    add(&mut live, &[label, line, body]);
                    let (rows, selected) = picker.window();
                    if rows.is_empty() {
                        let [label, line] = lead("", PLAIN);
                        let body = span("no match, enter uses the name as typed", DIM);
                        add(&mut live, &[label, line, body]);
                    }
                    for (i, model) in rows.iter().enumerate() {
                        let style = if i == selected { FILL } else { PLAIN };
                        let [label, line] =
                            lead(if *model == self.model { "in use" } else { "" }, ACCENT);
                        let body = span(format!(" {} ", sanitize(model)), style);
                        add(&mut live, &[label, line, body]);
                    }
                }
            }
        } else {
            let thought = sanitize(&self.thinking);
            if self.turn.is_some() {
                if let Some(last) = thought.lines().rev().find(|l| !l.trim().is_empty()) {
                    add(&mut live, &[span(GAP, DIM)]);
                    let [label, line] = lead("think", DIM);
                    add(&mut live, &[label, line, span(last, ITALIC)]);
                }
                for queued in &self.queued {
                    let preview = sanitize(queued).replace('\n', " ");
                    let [label, line] = lead("next", DIM);
                    add(&mut live, &[label, line, span(preview, DIM)]);
                }
            }

            add(&mut live, &[]);
            let mut badges = Vec::new();
            let (left, right);
            if let Some(turn) = &self.turn {
                badges.push((" BUSY ", FILL));
                let doing = match self.calls.first() {
                    Some(call) => sanitize(&call.name),
                    None if !thought.trim().is_empty() => "reasoning".into(),
                    None if self.in_reply || !self.partial.is_empty() => "writing".into(),
                    None => "waiting on model".into(),
                };
                let secs = turn.started.elapsed().as_secs();
                left = format!("{} {secs}s {doing}", slider(self.frame));
                right = "esc stops".to_string();
            } else {
                badges.push((" READY ", FILL));
                let armed = self
                    .quit_armed
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                left = if armed {
                    "ctrl+c again to quit".to_string()
                } else {
                    let root = self.opts.workspace.file_name().unwrap_or_default();
                    sanitize(&root.to_string_lossy())
                };
                right = format!(
                    "{} · {} · {} tokens",
                    sanitize(&self.model),
                    self.effort_label(),
                    self.tokens
                );
            }
            if self.opts.auto_approve {
                badges.push((" GATE OPEN ", FILL_WARN));
            }
            add(&mut live, &strip(max, &badges, &left, &right));

            let typed = self.editor.text();
            let mask = typed.starts_with("/key ").then_some(5);
            let (rows, (row, col)) = self.editor.layout(max - GUTTER, mask);
            let first_shown = row.saturating_sub(7);
            cursor = (live.len() + row - first_shown, GUTTER + col);
            for (i, line) in rows.iter().enumerate().skip(first_shown).take(8) {
                let [label, bar] = prompt_lead(if i == 0 { "you" } else { "" });
                let body = if typed.is_empty() {
                    span("What needs doing? Type / for commands", DIM)
                } else {
                    span(line.as_str(), PLAIN)
                };
                add(&mut live, &[label, bar, body]);
            }

            let matches = self.menu_matches();
            let selected = self.menu.min(matches.len().saturating_sub(1));
            for (i, (name, about)) in matches.iter().enumerate() {
                let style = if i == selected { FILL } else { PLAIN };
                let [label, line] = lead("", PLAIN);
                let name = span(format!(" {name:<9}"), style);
                add(
                    &mut live,
                    &[label, line, name, span(format!("  {about}"), DIM)],
                );
            }
        }

        self.screen.draw(&self.out, &live, cursor)?;
        self.out.clear();
        Ok(())
    }
}

/// The line on its own, aligned with the one [`lead`] draws.
const GAP: &str = "       │";

/// Gutter label plus the line. Labels are ASCII and at most six columns.
fn lead(label: &str, style: &'static str) -> [Span; 2] {
    [span(format!("{label:>6}"), style), span(" │ ", DIM)]
}

/// Like [`lead`], with the heavy line that marks where input goes.
fn prompt_lead(label: &str) -> [Span; 2] {
    [span(format!("{label:>6}"), BOLD), span(" ┃ ", ACCENT)]
}

/// What a session-wide grant covers: the tool and the reason it asked. When the reason does not
/// say what the command does, the grant covers only that exact call.
pub(crate) fn grant_key(approval: &ApprovalRequest) -> (String, String) {
    let mut key = approval.reason.clone();
    if key.contains(CAN_RUN_ANYTHING) {
        key.push('\n');
        key.push_str(&approval.tool_call.arguments);
    }
    (approval.tool_call.name.clone(), key)
}

/// Gutter word for a tool, and whether it says enough to omit the tool's name.
fn tool_label(name: &str) -> (&'static str, bool) {
    match name {
        "read_file" => ("read", true),
        "write_file" => ("write", true),
        "edit_file" => ("edit", true),
        "list_dir" => ("list", true),
        "grep_search" => ("grep", true),
        "bash" => ("run", true),
        "web_fetch" => ("fetch", true),
        "web_search" => ("search", true),
        name if name.starts_with(MCP_TOOL_PREFIX) => ("mcp", false),
        _ => ("tool", false),
    }
}

/// A bead travelling back and forth along a line.
fn slider(frame: usize) -> String {
    const CELLS: usize = 7;
    let step = frame % (2 * CELLS - 2);
    let at = step.min(2 * CELLS - 2 - step);
    (0..CELLS)
        .map(|i| if i == at { '●' } else { '─' })
        .collect()
}

/// Full-width status strip: badges, then `left`, with `right` flush to the
/// edge when there is room for it.
fn strip(max: usize, badges: &[(&str, &'static str)], left: &str, right: &str) -> Vec<Span> {
    let mut row: Vec<Span> = badges.iter().map(|(t, s)| span(*t, s)).collect();
    let badges: usize = badges.iter().map(|(t, _)| text::width(t)).sum();
    let left = truncate(&format!(" {left} "), max.saturating_sub(badges));
    let used = badges + text::width(&left);
    row.push(span(left, STRIP));
    let right = format!("{right} ");
    let room = max.saturating_sub(used);
    let right = if text::width(&right) <= room {
        right
    } else {
        String::new()
    };
    row.push(span(" ".repeat(room - text::width(&right)), STRIP));
    row.push(span(right, STRIP_DIM));
    row
}

/// The argument that best identifies a tool call, else the raw JSON.
fn summarize_args(call: &ToolCall) -> String {
    let parsed = call.parse_arguments().ok();
    let main = parsed.as_ref().and_then(|v| {
        ["command", "pattern", "url", "query", "path"]
            .iter()
            .find_map(|k| v.get(k).and_then(|x| x.as_str()))
    });
    sanitize(main.unwrap_or(&call.arguments)).replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_always_fills_the_row_exactly() {
        let badges = [(" READY ", FILL), (" GATE OPEN ", FILL_WARN)];
        for max in [10, 19, 30, 60, 120] {
            let row = strip(max, &badges, "workspace", "model · effort · 0 tokens");
            let total: usize = row[2..].iter().map(|(t, _)| text::width(t)).sum();
            assert_eq!(18 + total, max.max(18));
        }
    }

    #[test]
    fn gutter_constants_agree() {
        for [label, line] in [lead("in use", PLAIN), prompt_lead("you")] {
            assert_eq!(text::width(&label.0) + text::width(&line.0), GUTTER);
        }
        assert_eq!(text::width(GAP) + 1, GUTTER);
    }

    #[test]
    fn slider_bounces_with_one_bead() {
        let beads: Vec<_> = (0..13).map(|f| slider(f).find('●').unwrap() / 3).collect();
        assert_eq!(beads, [0, 1, 2, 3, 4, 5, 6, 5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn a_vague_reason_is_granted_only_for_the_same_command() {
        let key = |reason: &str, command: &str| {
            grant_key(&ApprovalRequest {
                approval_id: "a".into(),
                session_id: "s".into(),
                turn_id: "t".into(),
                tool_call: harness_proto::ToolCall {
                    id: "c".into(),
                    name: "bash".into(),
                    arguments: command.into(),
                    item_id: None,
                    extra: None,
                },
                reason: reason.into(),
                remaining_tool_calls: vec![],
                created_at: chrono::Utc::now(),
            })
        };
        assert_eq!(key("`npm test` is new", "a"), key("`npm test` is new", "b"));
        let vague = format!("`python3` {CAN_RUN_ANYTHING}");
        assert_eq!(key(&vague, "a"), key(&vague, "a"));
        assert_ne!(key(&vague, "a"), key(&vague, "b"));
    }
}
