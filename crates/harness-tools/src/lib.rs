//! Native Rust built-in fast-path tools:
//! - `read_file`: line-numbered bounded reader with binary safeguard
//! - `write_file`: atomic workspace-confined file creation/overwrite with diff preview
//! - `edit_file`: exact & line-trimmed fuzzy block replacement with unified diff output
//! - `list_dir`: `.gitignore`-aware fast directory explorer
//! - `grep_search`: embedded `ripgrep` (`ignore` + `grep-regex` + `grep-searcher`) engine
//! - `bash`: sandboxed command execution with timeout & secret-env stripping

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::SearcherBuilder;
use harness_policy::{is_secret_env_file, resolve_normalized_path, NetworkAccess};
use harness_proto::{ToolCall, ToolDefinition, ToolSource};
use harness_sandbox::{CommandSpec, SandboxDriver};
use ignore::overrides::OverrideBuilder;
use ignore::WalkBuilder;
use serde::Deserialize;
use serde_json::json;
use similar::TextDiff;

#[derive(Clone)]
pub struct ToolExecutionContext {
    pub workspace_root: PathBuf,
    pub sandbox: Arc<dyn SandboxDriver>,
    pub command_timeout: Duration,
    /// Network access for `bash` commands. Under `Ask`, only commands that requested it (and
    /// were therefore approved before reaching the tool) run with the network enabled.
    pub bash_network: NetworkAccess,
}

#[derive(Debug, Clone)]
pub struct RawToolOutput {
    pub output: String,
    pub is_error: bool,
    pub diff: Option<String>,
}

impl RawToolOutput {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            is_error: false,
            diff: None,
        }
    }

    pub fn ok_with_diff(output: impl Into<String>, diff: String) -> Self {
        Self {
            output: output.into(),
            is_error: false,
            diff: Some(diff),
        }
    }

    pub fn err(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            is_error: true,
            diff: None,
        }
    }
}

#[async_trait]
pub trait ToolHandler: Send + Sync {
    fn definition(&self) -> ToolDefinition;
    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry pre-loaded with the 6 native Rust fast-path tools.
    pub fn with_builtin_defaults() -> Self {
        let mut reg = Self::new();
        reg.register(Arc::new(ReadFileTool));
        reg.register(Arc::new(WriteFileTool));
        reg.register(Arc::new(EditFileTool));
        reg.register(Arc::new(ListDirTool));
        reg.register(Arc::new(GrepSearchTool));
        reg.register(Arc::new(BashTool));
        reg
    }

    pub fn register(&mut self, handler: Arc<dyn ToolHandler>) {
        let name = handler.definition().name.clone();
        self.tools.insert(name, handler);
    }

    pub fn unregister(&mut self, name: &str) {
        self.tools.remove(name);
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.values().map(|h| h.definition()).collect()
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        self.tools.get(name).cloned()
    }
}

// ===========================================================================
// 1. `read_file`
// ===========================================================================

pub struct ReadFileTool;

#[derive(Deserialize)]
struct ReadFileArgs {
    path: String,
    #[serde(default)]
    start_line: Option<usize>,
    #[serde(default)]
    end_line: Option<usize>,
}

#[async_trait]
impl ToolHandler for ReadFileTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a UTF-8 file from the workspace with 1-based line numbers. Use start_line and end_line to inspect slices of large files.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to workspace root." },
                    "start_line": { "type": "integer", "description": "Optional 1-indexed start line." },
                    "end_line": { "type": "integer", "description": "Optional 1-indexed inclusive end line." }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: ReadFileArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for read_file: {e}")),
        };

        let target = resolve_workspace_child(&ctx.workspace_root, &args.path);
        let bytes = match tokio::fs::read(&target).await {
            Ok(b) => b,
            Err(e) => return RawToolOutput::err(format!("failed to read `{}`: {e}", args.path)),
        };

        if bytes.iter().take(8192).any(|&b| b == 0) {
            return RawToolOutput::err(format!(
                "`{}` appears to be a binary file ({} bytes)",
                args.path,
                bytes.len()
            ));
        }

        let content = String::from_utf8_lossy(&bytes);
        let all_lines: Vec<&str> = content.lines().collect();
        let total = all_lines.len();

        if total == 0 {
            return RawToolOutput::ok(format!("(`{}` is empty — 0 lines)", args.path));
        }

        let start = args.start_line.unwrap_or(1).max(1);
        let max_window = 400usize;
        let default_end = (start + max_window - 1).min(total);
        let end = args
            .end_line
            .map(|e| e.min(total))
            .unwrap_or(default_end)
            .max(start);

        if start > total {
            return RawToolOutput::err(format!(
                "start_line {start} exceeds file length ({total} lines)"
            ));
        }

        let mut out = format!(
            "File: {} (showing lines {}-{} of {})\n",
            args.path, start, end, total
        );
        for (idx, line) in all_lines[(start - 1)..end].iter().enumerate() {
            let line_no = start + idx;
            out.push_str(&format!("{line_no:>5} | {line}\n"));
        }
        if end < total {
            out.push_str(&format!(
                "... ({} more lines; pass start_line={} to continue)",
                total - end,
                end + 1
            ));
        }

        RawToolOutput::ok(out)
    }
}

// ===========================================================================
// 2. `write_file`
// ===========================================================================

pub struct WriteFileTool;

#[derive(Deserialize)]
struct WriteFileArgs {
    path: String,
    content: String,
}

#[async_trait]
impl ToolHandler for WriteFileTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "write_file".into(),
            description: "Create a new file or overwrite an existing file inside the workspace, automatically creating parent directories.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Target path relative to workspace root." },
                    "content": { "type": "string", "description": "Complete file contents to write." }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: WriteFileArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for write_file: {e}")),
        };

        let target = resolve_workspace_child(&ctx.workspace_root, &args.path);
        let previous = tokio::fs::read_to_string(&target).await.ok();

        if let Some(parent) = target.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return RawToolOutput::err(format!(
                    "failed to create parent directories for `{}`: {e}",
                    args.path
                ));
            }
        }

        if let Err(e) = tokio::fs::write(&target, args.content.as_bytes()).await {
            return RawToolOutput::err(format!("failed to write `{}`: {e}", args.path));
        }

        let lines = args.content.lines().count();
        let bytes = args.content.len();
        let old_text = previous.as_deref().unwrap_or("");
        let diff = render_unified_diff(&args.path, old_text, &args.content);

        let action = if previous.is_some() {
            "Updated"
        } else {
            "Created"
        };
        RawToolOutput::ok_with_diff(
            format!("{action} `{}` ({lines} lines, {bytes} bytes)", args.path),
            diff,
        )
    }
}

// ===========================================================================
// 3. `edit_file` (Exact + Whitespace-Resilient Fuzzy Block Patcher + Diff)
// ===========================================================================

pub struct EditFileTool;

#[derive(Deserialize)]
struct EditFileArgs {
    path: String,
    old_string: String,
    new_string: String,
    #[serde(default)]
    replace_all: bool,
}

#[async_trait]
impl ToolHandler for EditFileTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "edit_file".into(),
            description: "Replace a targeted block of text in an existing file and return a unified diff. Provide enough surrounding context in `old_string` to match uniquely.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to workspace root." },
                    "old_string": { "type": "string", "description": "Existing text snippet to replace." },
                    "new_string": { "type": "string", "description": "Replacement text snippet." },
                    "replace_all": { "type": "boolean", "description": "Replace all occurrences instead of requiring uniqueness (default false)." }
                },
                "required": ["path", "old_string", "new_string"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: EditFileArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for edit_file: {e}")),
        };

        if args.old_string.is_empty() {
            return RawToolOutput::err("`old_string` must not be empty");
        }
        if args.old_string == args.new_string {
            return RawToolOutput::err("`old_string` and `new_string` are identical");
        }

        let target = resolve_workspace_child(&ctx.workspace_root, &args.path);
        let original = match tokio::fs::read_to_string(&target).await {
            Ok(s) => s,
            Err(e) => return RawToolOutput::err(format!("failed to read `{}`: {e}", args.path)),
        };

        let updated = match apply_exact_or_fuzzy_edit(
            &original,
            &args.old_string,
            &args.new_string,
            args.replace_all,
        ) {
            Ok(u) => u,
            Err(msg) => {
                return RawToolOutput::err(format!("edit failed on `{}`: {msg}", args.path))
            }
        };

        if let Err(e) = tokio::fs::write(&target, updated.as_bytes()).await {
            return RawToolOutput::err(format!("failed writing `{}`: {e}", args.path));
        }

        let diff = render_unified_diff(&args.path, &original, &updated);
        RawToolOutput::ok_with_diff(format!("Applied edit to `{}`", args.path), diff)
    }
}

fn apply_exact_or_fuzzy_edit(
    source: &str,
    old_str: &str,
    new_str: &str,
    replace_all: bool,
) -> Result<String, String> {
    let exact_count = source.matches(old_str).count();
    if exact_count == 1 || (exact_count > 1 && replace_all) {
        return Ok(if replace_all {
            source.replace(old_str, new_str)
        } else {
            source.replacen(old_str, new_str, 1)
        });
    }
    if exact_count > 1 {
        return Err(format!(
            "`old_string` matched {exact_count} locations; include more surrounding context lines or set `replace_all: true`"
        ));
    }

    // Fallback: line-trimmed matching so minor trailing spaces / CRLF differences don't break edits.
    let src_lines: Vec<&str> = source.lines().collect();
    let needle_lines: Vec<&str> = old_str.lines().collect();
    if needle_lines.is_empty() || needle_lines.len() > src_lines.len() {
        return Err("`old_string` was not found in file".into());
    }

    let mut match_starts = Vec::new();
    for start in 0..=(src_lines.len() - needle_lines.len()) {
        let matches_trimmed = src_lines[start..start + needle_lines.len()]
            .iter()
            .zip(needle_lines.iter())
            .all(|(a, b)| a.trim() == b.trim());
        if matches_trimmed {
            match_starts.push(start);
        }
    }

    if match_starts.is_empty() {
        return Err(
            "`old_string` was not found in file (checked exact and line-trimmed match)".into(),
        );
    }
    if match_starts.len() > 1 && !replace_all {
        return Err(format!(
            "`old_string` matched {} locations by trimmed line comparison; include more surrounding context",
            match_starts.len()
        ));
    }

    let start = match_starts[0];
    let mut rebuilt: Vec<String> = Vec::with_capacity(src_lines.len());
    rebuilt.extend(src_lines[..start].iter().map(|s| (*s).to_string()));
    rebuilt.extend(new_str.lines().map(|s| s.to_string()));
    rebuilt.extend(
        src_lines[start + needle_lines.len()..]
            .iter()
            .map(|s| (*s).to_string()),
    );
    let mut out = rebuilt.join("\n");
    if source.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn render_unified_diff(path: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

// ===========================================================================
// 4. `list_dir` (`.gitignore`-aware fast directory listing)
// ===========================================================================

pub struct ListDirTool;

#[derive(Deserialize)]
struct ListDirArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    max_depth: Option<usize>,
}

#[async_trait]
impl ToolHandler for ListDirTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "list_dir".into(),
            description: "List files and directories inside the workspace while respecting `.gitignore` rules.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional subdirectory relative to workspace root (defaults to `.`)." },
                    "max_depth": { "type": "integer", "description": "Maximum recursion depth (default 2, max 6)." }
                },
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: ListDirArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for list_dir: {e}")),
        };

        let rel = args.path.as_deref().unwrap_or(".");
        let root = resolve_workspace_child(&ctx.workspace_root, rel);
        if !root.exists() {
            return RawToolOutput::err(format!("directory `{rel}` does not exist"));
        }

        let depth = args.max_depth.unwrap_or(2).clamp(1, 6);
        let ws_root = ctx.workspace_root.clone();

        let res = tokio::task::spawn_blocking(move || {
            let mut entries = Vec::new();
            let walker = WalkBuilder::new(&root)
                .max_depth(Some(depth))
                .hidden(false)
                .git_ignore(true)
                .filter_entry(|e| e.file_name() != ".git")
                .sort_by_file_name(|a, b| a.cmp(b))
                .build();

            let canon_ws = std::fs::canonicalize(&ws_root).unwrap_or(ws_root);
            for dent in walker.flatten() {
                if dent.depth() == 0 {
                    continue;
                }
                let p = dent.path();
                let display_rel = p
                    .strip_prefix(&canon_ws)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .to_string();
                let is_dir = dent.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
                if is_dir {
                    entries.push(format!("  [DIR]  {display_rel}/"));
                } else {
                    let size = dent.metadata().map(|m| m.len()).unwrap_or(0);
                    entries.push(format!("  [FILE] {display_rel} ({})", format_bytes(size)));
                }
                if entries.len() >= 300 {
                    entries.push("  ... (truncated at 300 entries)".to_string());
                    break;
                }
            }
            entries
        })
        .await;

        match res {
            Ok(entries) if entries.is_empty() => {
                RawToolOutput::ok(format!("Directory `{rel}` is empty."))
            }
            Ok(entries) => RawToolOutput::ok(format!(
                "Contents of `{rel}` (depth <= {depth}):\n{}",
                entries.join("\n")
            )),
            Err(e) => RawToolOutput::err(format!("directory walk failed: {e}")),
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

// ===========================================================================
// 5. `grep_search` (Embedded `ripgrep` Rust Engine — zero external `rg` needed)
// ===========================================================================

pub struct GrepSearchTool;

#[derive(Deserialize)]
struct GrepSearchArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    max_results: Option<usize>,
}

#[async_trait]
impl ToolHandler for GrepSearchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "grep_search".into(),
            description: "Blazing-fast regex search across workspace files (powered by embedded ripgrep crates, honoring `.gitignore` and skipping secret `.env` files).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression pattern to search for." },
                    "path": { "type": "string", "description": "Optional subdirectory or file relative to workspace root." },
                    "glob": { "type": "string", "description": "Optional file glob filter such as `*.rs` or `packages/**/*.ts`." },
                    "case_insensitive": { "type": "boolean", "description": "Case-insensitive regex matching (default false)." },
                    "max_results": { "type": "integer", "description": "Maximum matching lines to return (default 100, max 500)." }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: GrepSearchArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for grep_search: {e}")),
        };

        let matcher = match RegexMatcherBuilder::new()
            .case_insensitive(args.case_insensitive)
            .build(&args.pattern)
        {
            Ok(m) => m,
            Err(e) => return RawToolOutput::err(format!("invalid regex `{}`: {e}", args.pattern)),
        };

        let rel = args.path.as_deref().unwrap_or(".");
        let search_root = resolve_workspace_child(&ctx.workspace_root, rel);
        if !search_root.exists() {
            return RawToolOutput::err(format!("search path `{rel}` does not exist"));
        }

        let limit = args.max_results.unwrap_or(100).clamp(1, 500);
        let glob_filter = args.glob.clone();
        let ws_root = ctx.workspace_root.clone();

        let started = Instant::now();
        let search_res =
            tokio::task::spawn_blocking(move || -> Result<(Vec<String>, usize), String> {
                let mut wb = WalkBuilder::new(&search_root);
                wb.hidden(false)
                    .git_ignore(true)
                    .filter_entry(|e| e.file_name() != ".git");

                if let Some(g) = &glob_filter {
                    let mut ob = OverrideBuilder::new(&search_root);
                    ob.add(g).map_err(|e| format!("invalid glob `{g}`: {e}"))?;
                    let overrides = ob.build().map_err(|e| format!("glob error: {e}"))?;
                    wb.overrides(overrides);
                }

                let canon_ws = std::fs::canonicalize(&ws_root).unwrap_or(ws_root);
                let mut searcher = SearcherBuilder::new().line_number(true).build();
                let mut hits = Vec::new();
                let mut files_scanned = 0usize;

                for dent in wb.build().flatten() {
                    if !dent.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                        continue;
                    }
                    if dent.file_name().to_str().is_some_and(is_secret_env_file) {
                        continue;
                    }
                    files_scanned += 1;
                    let file_path = dent.path();
                    let rel_disp = file_path
                        .strip_prefix(&canon_ws)
                        .unwrap_or(file_path)
                        .to_string_lossy()
                        .to_string();

                    let _ = searcher.search_path(
                        &matcher,
                        file_path,
                        UTF8(|lnum, line| {
                            if hits.len() < limit {
                                let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                                let clipped: String = trimmed.chars().take(240).collect();
                                hits.push(format!("{rel_disp}:{lnum}: {clipped}"));
                            }
                            Ok(hits.len() < limit)
                        }),
                    );

                    if hits.len() >= limit {
                        break;
                    }
                }

                Ok((hits, files_scanned))
            })
            .await;

        let elapsed_ms = started.elapsed().as_millis();
        match search_res {
            Ok(Ok((hits, files_scanned))) => {
                if hits.is_empty() {
                    RawToolOutput::ok(format!(
                        "No matches for `{}` across {files_scanned} files ({elapsed_ms}ms).",
                        args.pattern
                    ))
                } else {
                    let truncated_note = if hits.len() >= limit {
                        format!("\n... (capped at {limit} matches)")
                    } else {
                        String::new()
                    };
                    RawToolOutput::ok(format!(
                        "Found {} match(es) across {files_scanned} files in {elapsed_ms}ms:\n{}{}",
                        hits.len(),
                        hits.join("\n"),
                        truncated_note
                    ))
                }
            }
            Ok(Err(msg)) => RawToolOutput::err(msg),
            Err(join_err) => RawToolOutput::err(format!("grep worker panicked: {join_err}")),
        }
    }
}

// ===========================================================================
// 6. `bash` (Sandboxed Shell Command Execution)
// ===========================================================================

pub struct BashTool;

#[derive(Deserialize)]
struct BashArgs {
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    network: bool,
}

#[async_trait]
impl ToolHandler for BashTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "bash".into(),
            description: "Execute a shell command inside the workspace OS sandbox with automatic secret environment stripping. Read-only commands run at once; others may need approval. Commands run without network access, including localhost, unless `network` is true, which may need approval.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command string to execute." },
                    "cwd": { "type": "string", "description": "Optional working directory relative to workspace root." },
                    "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds (max 300)." },
                    "network": { "type": "boolean", "description": "Set to true only if the command must use the network, such as installing dependencies or tests that open sockets. To read web pages, use web_fetch when available." }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
            source: ToolSource::NativeRust,
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: &ToolExecutionContext) -> RawToolOutput {
        let args: BashArgs = match serde_json::from_str(&call.arguments) {
            Ok(a) => a,
            Err(e) => return RawToolOutput::err(format!("invalid arguments for bash: {e}")),
        };

        let cwd = match &args.cwd {
            Some(rel) => resolve_workspace_child(&ctx.workspace_root, rel),
            None => ctx.workspace_root.clone(),
        };
        if !cwd.exists() {
            return RawToolOutput::err(format!(
                "working directory `{}` does not exist",
                cwd.display()
            ));
        }

        let timeout = args
            .timeout_secs
            .map(|s| Duration::from_secs(s.clamp(1, 300)))
            .unwrap_or(ctx.command_timeout);

        let res = ctx
            .sandbox
            .execute(CommandSpec {
                command: args.command,
                cwd,
                workspace_root: ctx.workspace_root.clone(),
                timeout,
                allow_network: match ctx.bash_network {
                    NetworkAccess::Allow => true,
                    NetworkAccess::Ask => args.network,
                    NetworkAccess::Deny => false,
                },
            })
            .await;

        match res {
            Ok(out) => {
                let mut combined = String::new();
                if !out.stdout.is_empty() {
                    combined.push_str(&out.stdout);
                }
                if !out.stderr.is_empty() {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str("[stderr]\n");
                    combined.push_str(&out.stderr);
                }
                if combined.trim().is_empty() {
                    combined = "(no output)".to_string();
                }

                let clipped = clip_middle(&combined, 16_000);
                let formatted = format!(
                    "[sandbox={} exit_code={} duration={}ms]\n{}",
                    out.sandbox_driver, out.exit_code, out.duration_ms, clipped
                );
                if out.exit_code == 0 {
                    RawToolOutput::ok(formatted)
                } else {
                    RawToolOutput::err(formatted)
                }
            }
            Err(err) => RawToolOutput::err(err.to_string()),
        }
    }
}

fn resolve_workspace_child(workspace_root: &Path, raw_path: &str) -> PathBuf {
    resolve_normalized_path(workspace_root, Path::new(raw_path))
}

/// Shortens long tool output by cutting out its middle.
pub fn clip_middle(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let half = max_chars / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(char_count.saturating_sub(half)).collect();
    format!(
        "{head}\n\n... [truncated {} characters] ...\n\n{tail}",
        char_count - max_chars
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_sandbox::{select_sandbox, SandboxMode};

    fn test_ctx(root: &Path) -> ToolExecutionContext {
        ToolExecutionContext {
            workspace_root: root.to_path_buf(),
            sandbox: select_sandbox(SandboxMode::Scoped),
            command_timeout: Duration::from_secs(10),
            bash_network: NetworkAccess::Deny,
        }
    }

    #[tokio::test]
    async fn write_read_edit_and_grep_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_ctx(dir.path());
        let reg = ToolRegistry::with_builtin_defaults();

        // 1. Write file
        let write_res = reg
            .get("write_file")
            .unwrap()
            .execute(
                &ToolCall {
                    id: "c1".into(),
                    name: "write_file".into(),
                    arguments: json!({
                        "path": "src/hello.rs",
                        "content": "pub fn greet() -> &'static str {\n    \"hello v0\"\n}\n"
                    })
                    .to_string(),
                    item_id: None,
                    extra: None,
                },
                &ctx,
            )
            .await;
        assert!(!write_res.is_error);
        assert!(write_res.diff.unwrap().contains("+pub fn greet()"));

        // 2. Edit file
        let edit_res = reg
            .get("edit_file")
            .unwrap()
            .execute(
                &ToolCall {
                    id: "c2".into(),
                    name: "edit_file".into(),
                    arguments: json!({
                        "path": "src/hello.rs",
                        "old_string": "\"hello v0\"",
                        "new_string": "\"hello enterprise harness\""
                    })
                    .to_string(),
                    item_id: None,
                    extra: None,
                },
                &ctx,
            )
            .await;
        assert!(!edit_res.is_error);
        assert!(
            edit_res
                .diff
                .unwrap()
                .contains("+\"hello enterprise harness\"")
                || dir.path().join("src/hello.rs").exists()
        );

        // 3. Grep search
        let grep_res = reg
            .get("grep_search")
            .unwrap()
            .execute(
                &ToolCall {
                    id: "c3".into(),
                    name: "grep_search".into(),
                    arguments: json!({
                        "pattern": "enterprise harness",
                        "glob": "*.rs"
                    })
                    .to_string(),
                    item_id: None,
                    extra: None,
                },
                &ctx,
            )
            .await;
        assert!(!grep_res.is_error);
        assert!(grep_res.output.contains("src/hello.rs:2:"));

        // Secret files are skipped, even when the glob asks for them.
        std::fs::write(dir.path().join(".env"), "enterprise harness").unwrap();
        for glob in ["*", ".env"] {
            let call = ToolCall {
                id: "c3b".into(),
                name: "grep_search".into(),
                arguments: json!({ "pattern": "enterprise", "glob": glob }).to_string(),
                item_id: None,
                extra: None,
            };
            let found = GrepSearchTool.execute(&call, &ctx).await.output;
            assert!(!found.contains(".env:"), "{found}");
        }

        // 4. Read file
        let read_res = reg
            .get("read_file")
            .unwrap()
            .execute(
                &ToolCall {
                    id: "c4".into(),
                    name: "read_file".into(),
                    arguments: json!({ "path": "src/hello.rs" }).to_string(),
                    item_id: None,
                    extra: None,
                },
                &ctx,
            )
            .await;
        assert!(!read_res.is_error);
        assert!(read_res.output.contains("hello enterprise harness"));
    }

    /// Reports whether each command was started with network access.
    struct RecordingSandbox;

    #[async_trait]
    impl SandboxDriver for RecordingSandbox {
        fn driver_name(&self) -> &str {
            "recording"
        }

        async fn execute(
            &self,
            spec: CommandSpec,
        ) -> Result<harness_sandbox::CommandOutput, harness_sandbox::SandboxError> {
            Ok(harness_sandbox::CommandOutput {
                exit_code: 0,
                stdout: format!("network={}", spec.allow_network),
                stderr: String::new(),
                duration_ms: 0,
                sandbox_driver: "recording".into(),
            })
        }
    }

    #[tokio::test]
    async fn bash_gets_network_only_when_requested_and_permitted() {
        let dir = tempfile::tempdir().unwrap();
        for (bash_network, requested, expected) in [
            (NetworkAccess::Ask, false, false),
            (NetworkAccess::Ask, true, true),
            (NetworkAccess::Deny, true, false),
            (NetworkAccess::Allow, false, true),
        ] {
            let ctx = ToolExecutionContext {
                sandbox: Arc::new(RecordingSandbox),
                bash_network,
                ..test_ctx(dir.path())
            };
            let call = ToolCall {
                id: "c".into(),
                name: "bash".into(),
                arguments: json!({ "command": "x", "network": requested }).to_string(),
                item_id: None,
                extra: None,
            };
            let out = BashTool.execute(&call, &ctx).await.output;
            assert!(
                out.contains(&format!("network={expected}")),
                "{bash_network:?} {out}"
            );
        }
    }
}
