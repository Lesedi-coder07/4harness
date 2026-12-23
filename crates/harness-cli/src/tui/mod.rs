//! Interactive terminal UI: streaming transcript, tool cards, approval dialog
//! and a boxed multi-line prompt.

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
use harness_proto::{
    ApprovalRequest, PolicyDecision, ReasoningEffort, SessionEvent, TokenUsage, ToolCall,
    ToolResult, ToolSource, TurnStreamEvent,
};
use harness_providers::{
    ComposedHttpProvider, DynamicBearerAuth, OpenAiDialectKind, ProviderError,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use self::editor::Editor;
use self::picker::Picker;
use self::screen::Screen;
use self::text::*;

const COMMANDS: &[(&str, &str)] = &[
    ("/help", "Show commands and key bindings"),
    ("/model", "Pick a model, or /model <name>"),
    ("/effort", "Set reasoning effort: none…xhigh, or default"),
    ("/key", "Set the OpenAI API key for this run"),
    ("/tools", "List available tools"),
    ("/session", "Show session details"),
    ("/verify", "Verify the session's hash chain"),
    ("/events", "List persisted session events"),
    ("/clear", "Clear the screen and start a new session"),
    ("/quit", "Exit"),
];

const SPINNER: &[&str] = &["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"];

pub struct TuiOptions {
    pub engine: Arc<HarnessEngine>,
    pub provider: Arc<ComposedHttpProvider>,
    pub auth: Arc<DynamicBearerAuth>,
    pub session_id: String,
    pub resumed: bool,
    pub workspace: PathBuf,
    pub db_path: PathBuf,
    pub base_url: Option<String>,
    /// Set when the operator chose a wire dialect, so `/model` leaves it alone.
    pub pinned_dialect: Option<OpenAiDialectKind>,
    pub auto_approve: bool,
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
    allowed_tools: HashSet<String>,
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
        allowed_tools: HashSet::new(),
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

    fn push(&mut self, spans: &[Span]) {
        let rows = wrap(spans, self.width(), &[], &[]);
        self.out.extend(rows);
    }

    /// A `⎿`-indented result line under a command or tool call.
    fn detail(&mut self, text: &str, style: &'static str) {
        let max = self.width();
        for (i, line) in sanitize(text).lines().enumerate() {
            let first = if i == 0 { "  ⎿  " } else { "     " };
            self.out.extend(wrap(
                &[span(line, style)],
                max,
                &[span(first, DIM)],
                &[span("     ", PLAIN)],
            ));
        }
    }

    fn banner(&mut self) {
        let inner = self.width().min(72).saturating_sub(4);
        let effort = self.effort_label();
        let mut lines = vec![
            vec![
                span("✻ ", ACCENT_BOLD),
                span("Welcome to 4Harness ", BOLD),
                span(concat!("v", env!("CARGO_PKG_VERSION")), DIM),
            ],
            vec![],
            vec![span("/help for commands · esc interrupts a turn", DIM)],
            vec![],
            vec![
                span("model:   ", DIM),
                span(format!("{} ({effort})", self.model), PLAIN),
            ],
            vec![
                span("sandbox: ", DIM),
                span(self.opts.engine.sandbox_driver_name(), PLAIN),
            ],
            vec![
                span("cwd:     ", DIM),
                span(sanitize(&self.opts.workspace.display().to_string()), PLAIN),
            ],
        ];
        if !self.opts.auth.has_token() {
            lines.push(vec![]);
            lines.push(vec![span("No API key yet — run /key to set one", YELLOW)]);
        }

        let rule = "─".repeat(inner + 2);
        self.out.push(paint(&[span(format!("╭{rule}╮"), ACCENT)]));
        for line in lines {
            let mut used = 0;
            let mut row = vec![span("│ ", ACCENT)];
            for (t, style) in line {
                let t = truncate(&t, inner - used);
                used += text::width(&t);
                row.push((t, style));
            }
            row.push(span(" ".repeat(inner - used), PLAIN));
            row.push(span(" │", ACCENT));
            self.out.push(paint(&row));
        }
        self.out.push(paint(&[span(format!("╰{rule}╯"), ACCENT)]));
        if self.opts.auto_approve {
            self.push(&[span("⚠ --yes: approval prompts are auto-accepted", YELLOW)]);
        }
    }

    fn user_block(&mut self, prompt: &str) {
        self.out.push(String::new());
        let max = self.width();
        for (i, line) in sanitize(prompt).lines().enumerate() {
            let first = if i == 0 { "> " } else { "  " };
            self.out.extend(wrap(
                &[span(line, DIM)],
                max,
                &[span(first, ACCENT_BOLD)],
                &[span("  ", PLAIN)],
            ));
        }
    }

    fn reply_line(&mut self, line: &str) {
        if !self.in_reply && line.trim().is_empty() {
            return;
        }
        let first = if self.in_reply {
            span("  ", PLAIN)
        } else {
            self.out.push(String::new());
            span("⏺ ", ACCENT)
        };
        self.in_reply = true;
        let max = self.width();
        let rows = self
            .markdown
            .line(line, max, &[first], &[span("  ", PLAIN)]);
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
        let dot = if result.is_error { RED } else { GREEN };
        self.out.push(String::new());
        let max = self.width();
        self.out.extend(wrap(
            &[
                span(sanitize(&result.name), BOLD),
                span(format!("({})", truncate(&args, max * 2)), PLAIN),
            ],
            max,
            &[span("⏺ ", dot)],
            &[span("  ", PLAIN)],
        ));

        let output = sanitize(&result.output);
        let lines: Vec<&str> = output.lines().collect();
        if let Some(diff) = &result.diff {
            self.diff(diff);
        } else {
            let shown = 4;
            let mut body: Vec<String> = lines
                .iter()
                .take(shown)
                .map(|l| truncate(l, max.saturating_sub(5)))
                .collect();
            if lines.len() > shown {
                body.push(format!("… +{} lines", lines.len() - shown));
            }
            if body.is_empty() {
                body.push("(no output)".into());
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
        let max = self.width().saturating_sub(5);
        let lines: Vec<String> = sanitize(diff)
            .lines()
            .filter(|l| !l.starts_with("+++") && !l.starts_with("---"))
            .map(String::from)
            .collect();
        for (i, line) in lines.iter().take(30).enumerate() {
            let style = match line.chars().next() {
                Some('+') => GREEN,
                Some('-') => RED,
                Some('@') => CODE,
                _ => DIM,
            };
            let lead = if i == 0 { "  ⎿  " } else { "     " };
            self.out
                .push(paint(&[span(lead, DIM), span(truncate(line, max), style)]));
        }
        if lines.len() > 30 {
            self.detail(&format!("… +{} diff lines", lines.len() - 30), DIM);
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
                self.push(&[span(
                    sanitize(&format!("✗ Policy blocked {tool_name}: {reason}")),
                    RED,
                )]);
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
                if self.opts.auto_approve || self.allowed_tools.contains(&approval.tool_call.name) {
                    self.resolve(approval, true);
                } else {
                    self.show_approval(&approval);
                    self.approval = Some((approval, 0));
                }
                return;
            }
            Ok(Ok(TurnOutcome::Completed { usage, .. })) => self.usage_line(turn.started, &usage),
            Ok(Err(err)) => {
                self.out.push(String::new());
                self.push(&[span(sanitize(&format!("✗ {err}")), RED)]);
            }
            Err(err) => self.push(&[span(format!("✗ turn task failed: {err}"), RED)]),
        }
        self.calls.clear();
        if let Some(next) = self.queued.pop_front() {
            self.submit_prompt(next);
        }
    }

    fn usage_line(&mut self, started: Instant, usage: &TokenUsage) {
        self.out.push(String::new());
        self.push(&[span(
            format!(
                "✻ {}s · {} in ({} cached) · {} out",
                started.elapsed().as_secs(),
                usage.input_tokens,
                usage.cached_input_tokens,
                usage.output_tokens
            ),
            DIM,
        )]);
    }

    /// Print the complete request to scrollback so nothing being approved is hidden.
    fn show_approval(&mut self, approval: &ApprovalRequest) {
        self.out.push(String::new());
        self.push(&[
            span("⚠ Approval required: ", YELLOW),
            span(sanitize(&approval.tool_call.name), BOLD),
        ]);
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
        self.detail(&format!("Kept model {}", self.model.clone()), DIM);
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
                self.detail(&sanitize(&format!("Model set to {model}")), PLAIN);
            }
            Err(err) => self.detail(&err.to_string(), RED),
        }
    }

    fn approval_key(&mut self, code: KeyCode) {
        let Some((_, choice)) = &mut self.approval else {
            return;
        };
        let picked = match code {
            KeyCode::Up => {
                *choice = (*choice + 2) % 3;
                return;
            }
            KeyCode::Down | KeyCode::Tab => {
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
            self.allowed_tools.insert(approval.tool_call.name.clone());
        }
        self.resolve(approval, picked != 2);
    }

    fn interrupt(&mut self) {
        if let Some((approval, _)) = self.approval.take() {
            // Ctrl+C at the dialog rejects the call.
            self.resolve(approval, false);
            return;
        }
        if let Some(turn) = self.turn.take() {
            turn.handle.abort();
            self.flush_reply();
            self.thinking.clear();
            self.calls.clear();
            self.queued.clear();
            self.detail("Interrupted by user", RED);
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
        let base = self
            .opts
            .base_url
            .clone()
            .or_else(|| std::env::var("OPENAI_BASE_URL").ok());
        let kind = self
            .opts
            .pinned_dialect
            .unwrap_or_else(|| OpenAiDialectKind::auto_for_endpoint(&self.model, base.as_deref()));
        self.opts.provider.set_dialect_kind(kind).await;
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
                help.push("↑/↓ history · esc interrupt · ctrl+c twice to exit".into());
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
            "/key" if arg.is_empty() => {
                let status = match self.opts.auth.masked_token() {
                    Some(masked) => format!("Current key: {masked}. Replace with /key sk-..."),
                    None => "No key set. Type /key sk-... (input is masked)".into(),
                };
                self.detail(&status, PLAIN);
                self.editor.set("/key ");
            }
            "/key" => match self.opts.auth.set_token(arg) {
                Ok(()) => self.detail("API key set for this run (not written to disk)", GREEN),
                Err(err) => self.detail(&err.to_string(), RED),
            },
            "/tools" => {
                for t in engine.tool_definitions().await {
                    let badge = match t.source {
                        ToolSource::NativeRust => "rust",
                        ToolSource::RemoteWorker { .. } => "worker",
                        ToolSource::Mcp { .. } => "mcp",
                    };
                    let line = format!("{:<14} [{badge}] {}", t.name, t.description);
                    let line = truncate(&sanitize(&line), self.width().saturating_sub(5));
                    self.detail(&line, PLAIN);
                }
            }
            "/session" => {
                let info = format!(
                    "session:   {session}\nmodel:     {}\nsandbox:   {}\nworkspace: {}\ndatabase:  {}",
                    self.model,
                    engine.sandbox_driver_name(),
                    self.opts.workspace.display(),
                    self.opts.db_path.display()
                );
                self.detail(&info, PLAIN);
            }
            "/verify" => match engine.store().verify_session_chain(&session).await {
                Ok(count) => self.detail(&format!("✓ {count} hash-chained events intact"), GREEN),
                Err(err) => self.detail(&format!("✗ Integrity error: {err}"), RED),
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
            "/clear" => {
                match engine
                    .create_session(&self.opts.workspace, Some(&self.model), None)
                    .await
                {
                    Ok(id) => {
                        self.opts.session_id = id;
                        self.allowed_tools.clear();
                        self.tokens = 0;
                        self.out.clear();
                        self.screen.clear_all()?;
                        self.banner();
                    }
                    Err(err) => self.detail(&err.to_string(), RED),
                }
            }
            other => {
                let msg = format!("Unknown command {other} — try /help");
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
            let lead = if self.in_reply { "  " } else { "⏺ " };
            if !self.in_reply {
                add(&mut live, &[]);
            }
            let partial = sanitize(&self.partial);
            for row in wrap(
                &[span(partial, PLAIN)],
                max,
                &[span(lead, ACCENT)],
                &[span("  ", PLAIN)],
            ) {
                live.push((row, max));
            }
        }

        let cursor;
        if let Some((approval, choice)) = &self.approval {
            add(&mut live, &[]);
            add(&mut live, &[span("Do you want to proceed?", BOLD)]);
            let tool = sanitize(&approval.tool_call.name);
            let options = [
                "Yes".to_string(),
                format!("Yes, and don't ask again for {tool} this session"),
                "No (esc)".to_string(),
            ];
            let start = live.len();
            for (i, option) in options.iter().enumerate() {
                let (mark, style) = if i == *choice {
                    ("❯ ", ACCENT_BOLD)
                } else {
                    ("  ", PLAIN)
                };
                add(
                    &mut live,
                    &[
                        span(mark, style),
                        span(format!("{}. {option}", i + 1), style),
                    ],
                );
            }
            cursor = (start + choice, 0);
        } else if let Some(menu) = &self.model_menu {
            add(&mut live, &[]);
            match menu {
                ModelMenu::Loading(_) => {
                    add(
                        &mut live,
                        &[
                            span(format!("{} ", SPINNER[self.frame % SPINNER.len()]), ACCENT),
                            span("Loading models…", ACCENT),
                            span(" (esc to cancel)", DIM),
                        ],
                    );
                    cursor = (live.len() - 1, 0);
                }
                ModelMenu::Open(picker) => {
                    add(&mut live, &[span("Select a model", BOLD)]);
                    let prompt = "  filter: ";
                    let filter = sanitize(&picker.filter);
                    cursor = (live.len(), prompt.len() + text::width(&filter));
                    add(&mut live, &[span(prompt, DIM), span(filter, PLAIN)]);
                    let (rows, selected) = picker.window();
                    if rows.is_empty() {
                        add(
                            &mut live,
                            &[span("  no match · enter uses the typed name", DIM)],
                        );
                    }
                    for (i, model) in rows.iter().enumerate() {
                        let (mark, style) = if i == selected {
                            ("❯ ", ACCENT_BOLD)
                        } else {
                            ("  ", PLAIN)
                        };
                        let current = if *model == self.model { " ✔" } else { "" };
                        add(
                            &mut live,
                            &[
                                span(mark, style),
                                span(sanitize(model), style),
                                span(current, GREEN),
                            ],
                        );
                    }
                    let hint = format!(
                        "  {} models · ↑/↓ move · enter select · esc cancel",
                        picker.matches().len()
                    );
                    add(&mut live, &[span(hint, DIM)]);
                }
            }
        } else {
            if let Some(turn) = &self.turn {
                add(&mut live, &[]);
                let thought = sanitize(&self.thinking);
                let last = thought.lines().rev().find(|l| !l.trim().is_empty());
                let verb = if let Some(call) = self.calls.first() {
                    format!("Running {}…", sanitize(&call.name))
                } else if last.is_some() {
                    "Thinking…".into()
                } else {
                    "Working…".into()
                };
                add(
                    &mut live,
                    &[
                        span(format!("{} ", SPINNER[self.frame % SPINNER.len()]), ACCENT),
                        span(verb, ACCENT),
                        span(
                            format!(
                                " ({}s · esc to interrupt)",
                                turn.started.elapsed().as_secs()
                            ),
                            DIM,
                        ),
                    ],
                );
                if let Some(last) = last {
                    add(&mut live, &[span("  ", PLAIN), span(last, ITALIC)]);
                }
                for queued in &self.queued {
                    let preview = sanitize(queued).replace('\n', " ");
                    add(&mut live, &[span(format!("  queued: {preview}"), DIM)]);
                }
            }

            add(&mut live, &[]);
            let inner = max.saturating_sub(4);
            let typed = self.editor.text();
            let mask = typed.starts_with("/key ").then_some(5);
            let (rows, (row, col)) = self.editor.layout(inner.saturating_sub(2), mask);
            let first_shown = row.saturating_sub(7);
            let rule = "─".repeat(inner + 2);
            add(&mut live, &[span(format!("╭{rule}╮"), DIM)]);
            let top = live.len();
            for (i, line) in rows.iter().enumerate().skip(first_shown).take(8) {
                let lead = if i == 0 { "> " } else { "  " };
                let placeholder = typed.is_empty();
                let body = if placeholder {
                    truncate("Ask anything, or / for commands", inner.saturating_sub(2))
                } else {
                    line.clone()
                };
                let pad = inner.saturating_sub(2 + text::width(&body));
                add(
                    &mut live,
                    &[
                        span("│ ", DIM),
                        span(lead, ACCENT_BOLD),
                        span(body, if placeholder { DIM } else { PLAIN }),
                        span(" ".repeat(pad), PLAIN),
                        span(" │", DIM),
                    ],
                );
            }
            add(&mut live, &[span(format!("╰{rule}╯"), DIM)]);
            cursor = (top + row - first_shown, 4 + col);

            let matches = self.menu_matches();
            if matches.is_empty() {
                let armed = self
                    .quit_armed
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                let status = if armed {
                    "  Press ctrl+c again to exit".to_string()
                } else {
                    format!(
                        "  {} · {} · {} tokens{}",
                        self.model,
                        self.effort_label(),
                        self.tokens,
                        if self.opts.auto_approve {
                            " · auto-approve ON"
                        } else {
                            ""
                        }
                    )
                };
                add(&mut live, &[span(status, DIM)]);
            } else {
                let selected = self.menu.min(matches.len() - 1);
                for (i, (name, about)) in matches.iter().enumerate() {
                    let style = if i == selected { ACCENT_BOLD } else { DIM };
                    add(&mut live, &[span(format!("  {name:<10} {about}"), style)]);
                }
            }
        }

        self.screen.draw(&self.out, &live, cursor)?;
        self.out.clear();
        Ok(())
    }
}

/// The argument that best identifies a tool call, else the raw JSON.
fn summarize_args(call: &ToolCall) -> String {
    let parsed = call.parse_arguments().ok();
    let main = parsed.as_ref().and_then(|v| {
        ["command", "path", "pattern"]
            .iter()
            .find_map(|k| v.get(k).and_then(|x| x.as_str()))
    });
    sanitize(main.unwrap_or(&call.arguments)).replace('\n', " ")
}
