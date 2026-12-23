//! Governance policy engine and linear-time `O(n)` DLP secret redactor.

mod shell;
mod web;

use std::path::{Component, Path, PathBuf};

use aho_corasick::AhoCorasick;
use harness_proto::{PolicyDecision, ToolCall, MCP_TOOL_PREFIX};
use regex::Regex;
use serde::{Deserialize, Serialize};
use shell::{ShellRules, ShellVerdict};
use url::Url;

pub use shell::{is_secret_env_file, CAN_RUN_ANYTHING};
pub use web::{ip_allowed, NetworkAccess, WebPolicy};

/// Linear-time secret redactor using an `AhoCorasick` prefix pre-filter so clean
/// text incurs near-zero overhead while leaked API keys, tokens, JWTs, and PEM blocks
/// are scrubbed before leaving the workspace or entering audit logs.
pub struct SecretRedactor {
    prefilter: AhoCorasick,
    rules: Vec<(Regex, &'static str)>,
}

impl Default for SecretRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretRedactor {
    pub fn new() -> Self {
        let prefixes = [
            "sk-",
            "AKIA",
            "ASIA",
            "ghp_",
            "gho_",
            "github_pat_",
            "xoxb-",
            "xoxp-",
            "-----BEGIN",
            "eyJ",
        ];
        let prefilter = AhoCorasick::new(prefixes).expect("valid static Aho-Corasick needles");

        let rules = vec![
            (
                Regex::new(r"sk-ant-[A-Za-z0-9_-]{20,}").unwrap(),
                "[REDACTED:ANTHROPIC_KEY]",
            ),
            (
                Regex::new(r"sk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{20,}").unwrap(),
                "[REDACTED:OPENAI_KEY]",
            ),
            (
                Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap(),
                "[REDACTED:AWS_ACCESS_KEY]",
            ),
            (
                Regex::new(r"\b(?:ghp|gho)_[A-Za-z0-9]{20,}\b").unwrap(),
                "[REDACTED:GITHUB_TOKEN]",
            ),
            (
                Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b").unwrap(),
                "[REDACTED:GITHUB_TOKEN]",
            ),
            (
                Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{15,}\b").unwrap(),
                "[REDACTED:SLACK_TOKEN]",
            ),
            (
                Regex::new(
                    r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                )
                .unwrap(),
                "[REDACTED:PRIVATE_KEY]",
            ),
            (
                Regex::new(r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b")
                    .unwrap(),
                "[REDACTED:JWT]",
            ),
        ];

        Self { prefilter, rules }
    }

    /// Scrubs recognized credential patterns, returning `(scrubbed_text, redaction_count)`.
    pub fn redact(&self, input: &str) -> (String, usize) {
        if !self.prefilter.is_match(input) {
            return (input.to_string(), 0);
        }

        let mut current = input.to_string();
        let mut total_redactions = 0usize;

        for (re, replacement) in &self.rules {
            let matches = re.find_iter(&current).count();
            if matches > 0 {
                total_redactions += matches;
                current = re.replace_all(&current, *replacement).into_owned();
            }
        }

        (current, total_redactions)
    }

    /// Scrubs the JSON arguments of a tool call. Strings are redacted after decoding, because
    /// an escape such as `\n` right before a key hides it from the patterns.
    pub fn redact_json(&self, raw: &str) -> String {
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(raw) else {
            return self.redact(raw).0;
        };
        if self.redact_value(&mut value) {
            value.to_string()
        } else {
            raw.to_string()
        }
    }

    fn redact_value(&self, value: &mut serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => {
                let (clean, count) = self.redact(text);
                *text = clean;
                count > 0
            }
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |changed, item| self.redact_value(item) | changed),
            Value::Object(map) => {
                let mut changed = false;
                *map = std::mem::take(map)
                    .into_iter()
                    .map(|(key, mut item)| {
                        let (key, count) = self.redact(&key);
                        changed |= self.redact_value(&mut item) | (count > 0);
                        (key, item)
                    })
                    .collect();
                changed
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub enforce_workspace_boundary: bool,
    pub block_dotenv_reads: bool,
    /// Ask before any `bash` command that is not known to be read-only.
    pub require_approval_for_destructive_bash: bool,
    /// Command prefixes the operator lets run without asking, such as `cargo test`.
    #[serde(default)]
    pub bash_allow: Vec<String>,
    /// Set when the sandbox stops commands from reading secret `.env` files.
    #[serde(default)]
    pub secret_files_enforced: bool,
    /// Files and directories no tool may touch, such as the audit log.
    #[serde(default)]
    pub protected_paths: Vec<PathBuf>,
    /// Network access for `bash` commands that request it with `"network": true`.
    #[serde(default)]
    pub bash_network: NetworkAccess,
    /// Set when the sandbox cuts network access at the OS level. Otherwise commands that look
    /// like they use the network are gated by pattern, which is best effort only.
    #[serde(default)]
    pub bash_network_enforced: bool,
    /// MCP tools the operator lets run without asking, by full name. `mcp__<server>__*` covers
    /// every tool of a server.
    #[serde(default)]
    pub mcp_allow: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            enforce_workspace_boundary: true,
            block_dotenv_reads: true,
            require_approval_for_destructive_bash: true,
            bash_allow: Vec::new(),
            secret_files_enforced: false,
            protected_paths: Vec::new(),
            bash_network: NetworkAccess::default(),
            bash_network_enforced: false,
            mcp_allow: Vec::new(),
        }
    }
}

pub trait PolicyEngine: Send + Sync {
    fn evaluate(&self, tool_call: &ToolCall, workspace_root: &Path) -> PolicyDecision;
}

pub struct EnterprisePolicyEngine {
    config: PolicyConfig,
    deny_bash_patterns: Vec<(Regex, &'static str)>,
    approval_bash_patterns: Vec<(Regex, &'static str)>,
    network_bash_pattern: Regex,
    web: WebPolicy,
    redactor: SecretRedactor,
}

impl Default for EnterprisePolicyEngine {
    fn default() -> Self {
        Self::new(PolicyConfig::default())
    }
}

impl EnterprisePolicyEngine {
    pub fn new(config: PolicyConfig) -> Self {
        let deny_bash_patterns = vec![
            (
                Regex::new(r"(?i)\brm\b(?:\s+-\S+)*\s+/(?:\s|$|\*)").unwrap(),
                "refusing catastrophic root filesystem deletion",
            ),
            (
                Regex::new(r"(?i)(?:~|\$HOME)/\.ssh\b|(?:~|\$HOME)/\.aws/credentials\b").unwrap(),
                "direct shell access to host SSH/AWS credential directories is forbidden by policy",
            ),
            (
                Regex::new(r":\(\)\s*\{\s*:\|:\s*&\s*\}\s*;").unwrap(),
                "fork bomb blocked by policy",
            ),
        ];

        // Unlisted commands ask anyway. These give the riskiest ones their own reason, so that a
        // session-wide grant for `git push` does not also cover `git push -f`.
        let approval_bash_patterns = vec![
            (
                Regex::new(r"\bgit\b[^\n;|&]*\bpush\b[^\n;|&]*\s(?:--force|--mirror|--delete|-[a-zA-Z]*[fd]|\+\S)").unwrap(),
                "force-pushing git history requires human approval",
            ),
            (
                Regex::new(r"(?i)\bgit\b[^\n;|&]*\breset\b[^\n;|&]*--hard\b").unwrap(),
                "destructive `git reset --hard` requires human approval",
            ),
            (
                Regex::new(r"(?i)\brm\b[^\n;|&]*\s-(?:[a-z]*r|-recursive)").unwrap(),
                "recursive deletion (`rm -rf`) requires human approval",
            ),
            (
                Regex::new(r"(?i)\b(?:kubectl|helm)\b[^\n;|&]*\s(?:delete|apply|upgrade|uninstall)\b")
                    .unwrap(),
                "cluster mutation (`kubectl`/`helm`) requires human approval",
            ),
            (
                Regex::new(r"(?i)\b(?:terraform|tofu)\b[^\n;|&]*\s(?:apply|destroy)\b").unwrap(),
                "infrastructure mutation (`terraform`) requires human approval",
            ),
            (
                Regex::new(r"(?i)\b(?:curl|wget)\b[^\n]*\|\s*(?:sh|bash|zsh)\b").unwrap(),
                "piping remote network scripts into a shell requires human approval",
            ),
            (
                Regex::new(r"(?i)\bsudo\s+").unwrap(),
                "privilege escalation (`sudo`) requires human approval",
            ),
        ];

        Self {
            config,
            deny_bash_patterns,
            approval_bash_patterns,
            network_bash_pattern: Regex::new(
                r"(?i)\b(?:curl|wget|nc|ncat|netcat|socat|telnet|ssh|scp|sftp|rsync|ftp|dig|nslookup)\b|/dev/(?:tcp|udp)/|\bhttps?://|\bgit\s+(?:push|pull|fetch|clone)\b",
            )
            .unwrap(),
            web: WebPolicy::default(),
            redactor: SecretRedactor::new(),
        }
    }

    pub fn with_web_policy(mut self, web: WebPolicy) -> Self {
        self.web = web;
        self
    }

    /// Refuses outbound web arguments that contain a recognizable credential, including
    /// one hidden behind percent-encoding.
    fn check_outbound(&self, args: &serde_json::Value) -> PolicyDecision {
        let raw = args.to_string();
        let decoded = percent_encoding::percent_decode_str(&raw).decode_utf8_lossy();
        if self.redactor.redact(&raw).1 + self.redactor.redact(&decoded).1 > 0 {
            return PolicyDecision::Deny {
                reason: "request contains what looks like a secret; it was not sent".into(),
            };
        }
        PolicyDecision::Allow
    }

    /// An MCP tool can do anything, and what a server says about its own tools is not evidence,
    /// so only the operator can let one run without asking.
    fn check_mcp(&self, name: &str, server: &str, args: &serde_json::Value) -> PolicyDecision {
        if self.check_outbound(args) != PolicyDecision::Allow {
            return PolicyDecision::RequireApproval {
                reason: format!("sends what looks like a secret to MCP server `{server}`"),
            };
        }
        let prefix = format!("{MCP_TOOL_PREFIX}{server}__");
        let whole_server = format!("{prefix}*");
        let allowed = self
            .config
            .mcp_allow
            .iter()
            .any(|rule| rule == name || (*rule == whole_server && name.starts_with(&prefix)));
        if allowed {
            PolicyDecision::Allow
        } else {
            PolicyDecision::RequireApproval {
                reason: format!("calls MCP server `{server}`"),
            }
        }
    }

    fn check_bash_network(&self, args: &serde_json::Value, command: &str) -> PolicyDecision {
        let requested = args.get("network").and_then(|v| v.as_bool()) == Some(true);
        if requested {
            self.config
                .bash_network
                .decide("command requests network access")
        } else if !self.config.bash_network_enforced && self.network_bash_pattern.is_match(command)
        {
            self.config
                .bash_network
                .decide("command appears to use the network")
        } else {
            PolicyDecision::Allow
        }
    }

    fn check_path_safety(&self, raw_path: &str, workspace_root: &Path) -> PolicyDecision {
        let candidate = resolve_normalized_path(workspace_root, Path::new(raw_path));
        let normalized_root = normalize_lexical(workspace_root);

        if self.config.enforce_workspace_boundary && !candidate.starts_with(&normalized_root) {
            return PolicyDecision::Deny {
                reason: format!(
                    "path `{raw_path}` resolves outside workspace boundary `{}`",
                    normalized_root.display()
                ),
            };
        }

        if self
            .config
            .protected_paths
            .iter()
            .any(|p| candidate.starts_with(normalize_lexical(p)))
        {
            return PolicyDecision::Deny {
                reason: format!("path `{raw_path}` holds 4Harness's own state"),
            };
        }

        if let Some(name) = candidate.file_name().and_then(|n| n.to_str()) {
            if self.config.block_dotenv_reads && is_secret_env_file(name) {
                return deny_secret_file(name);
            }
        }

        PolicyDecision::Allow
    }

    /// Git runs programs named in `.git`, so writing there would let a later `git status`,
    /// which is not gated, run anything.
    fn check_git_metadata(&self, raw_path: &str, workspace_root: &Path) -> PolicyDecision {
        let candidate = resolve_normalized_path(workspace_root, Path::new(raw_path));
        let in_git = candidate
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"));
        if in_git {
            PolicyDecision::RequireApproval {
                reason: "changing `.git` can make git run programs".into(),
            }
        } else {
            PolicyDecision::Allow
        }
    }
}

fn deny_secret_file(name: &str) -> PolicyDecision {
    PolicyDecision::Deny {
        reason: format!(
            "access to secret environment file `{name}` is blocked by policy (use `.env.example` for schema reference)"
        ),
    }
}

impl PolicyEngine for EnterprisePolicyEngine {
    fn evaluate(&self, tool_call: &ToolCall, workspace_root: &Path) -> PolicyDecision {
        let args = match tool_call.parse_arguments() {
            Ok(v) => v,
            Err(e) => {
                return PolicyDecision::Deny {
                    reason: format!("malformed JSON tool arguments: {e}"),
                }
            }
        };

        match tool_call.name.as_str() {
            "read_file" | "write_file" | "edit_file" | "list_dir" | "grep_search" => {
                if let Some(path_str) = args.get("path").and_then(|v| v.as_str()) {
                    let verdict = self.check_path_safety(path_str, workspace_root);
                    if verdict != PolicyDecision::Allow {
                        return verdict;
                    }
                    if matches!(tool_call.name.as_str(), "write_file" | "edit_file") {
                        return self.check_git_metadata(path_str, workspace_root);
                    }
                }
                PolicyDecision::Allow
            }
            "bash" => {
                if let Some(cwd) = args.get("cwd").and_then(|v| v.as_str()) {
                    let verdict = self.check_path_safety(cwd, workspace_root);
                    if verdict != PolicyDecision::Allow {
                        return verdict;
                    }
                }

                let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
                for (re, reason) in &self.deny_bash_patterns {
                    if re.is_match(command) {
                        return PolicyDecision::Deny {
                            reason: (*reason).to_string(),
                        };
                    }
                }

                let review = shell::review(
                    command,
                    &ShellRules {
                        allow: &self.config.bash_allow,
                        workspace_root,
                        secret_files_enforced: self.config.secret_files_enforced,
                    },
                );
                if let (true, ShellVerdict::SecretFile(name)) =
                    (self.config.block_dotenv_reads, &review)
                {
                    return deny_secret_file(name);
                }

                let network = self.check_bash_network(&args, command);
                if matches!(network, PolicyDecision::Deny { .. }) {
                    return network;
                }

                // One approval covers the whole command, so the operator must see every reason.
                let mut reasons: Vec<&str> = Vec::new();
                if self.config.require_approval_for_destructive_bash {
                    let matched = self.approval_bash_patterns.iter();
                    reasons.extend(matched.filter(|(re, _)| re.is_match(command)).map(|r| r.1));
                    match &review {
                        ShellVerdict::Safe => {}
                        ShellVerdict::Ask(why) => reasons.extend(why.iter().map(String::as_str)),
                        ShellVerdict::SecretFile(_) => reasons.push("command names a secret file"),
                    }
                }
                if let PolicyDecision::RequireApproval { reason } = &network {
                    reasons.push(reason);
                }
                if reasons.is_empty() {
                    PolicyDecision::Allow
                } else {
                    PolicyDecision::RequireApproval {
                        reason: reasons.join("; "),
                    }
                }
            }
            "web_fetch" => {
                let outbound = self.check_outbound(&args);
                if outbound != PolicyDecision::Allow {
                    return outbound;
                }
                match args.get("url").and_then(|v| v.as_str()).map(Url::parse) {
                    Some(Ok(url)) => self.web.check_url(&url),
                    _ => PolicyDecision::Deny {
                        reason: "web_fetch needs a valid absolute `url`".into(),
                    },
                }
            }
            "web_search" => self.check_outbound(&args),
            name => match name.strip_prefix(MCP_TOOL_PREFIX) {
                Some(rest) => {
                    let server = rest.split_once("__").map_or(rest, |(server, _)| server);
                    self.check_mcp(name, server, &args)
                }
                None => PolicyDecision::Allow,
            },
        }
    }
}

/// Resolves relative paths, `..` components, and symlinks without requiring the target to exist.
pub fn resolve_normalized_path(base: &Path, target: &Path) -> PathBuf {
    normalize_lexical(&base.join(target))
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    // Resolve the part that exists, so a symlink above a missing file cannot hide an escape.
    for ancestor in out.ancestors().skip(1) {
        if let (Ok(canon), Ok(rest)) = (std::fs::canonicalize(ancestor), out.strip_prefix(ancestor))
        {
            return canon.join(rest);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_openai_aws_github_and_pem_secrets() {
        let redactor = SecretRedactor::new();
        let sample = "Keys: sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456 and AKIAIOSFODNN7EXAMPLE and ghp_1234567890abcdefghij12345";
        let (clean, count) = redactor.redact(sample);
        assert_eq!(count, 3);
        assert!(clean.contains("[REDACTED:OPENAI_KEY]"));
        assert!(clean.contains("[REDACTED:AWS_ACCESS_KEY]"));
        assert!(clean.contains("[REDACTED:GITHUB_TOKEN]"));
        assert!(!clean.contains("sk-proj-"));
        assert!(!clean.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn mcp_tools_ask_unless_the_operator_allowed_them() {
        let engine = EnterprisePolicyEngine::new(PolicyConfig {
            mcp_allow: vec!["mcp__docs__*".into(), "mcp__gh__search".into()],
            ..PolicyConfig::default()
        });
        let evaluate = |name: &str, args: serde_json::Value| {
            let call = ToolCall {
                id: "1".into(),
                name: name.into(),
                arguments: args.to_string(),
                item_id: None,
                extra: None,
            };
            engine.evaluate(&call, Path::new("/"))
        };
        let asks = |name: &str| match evaluate(name, json!({ "q": "x" })) {
            PolicyDecision::RequireApproval { reason } => reason,
            other => panic!("{name}: {other:?}"),
        };
        for name in ["mcp__docs__read", "mcp__docs__a__b", "mcp__gh__search"] {
            assert_eq!(evaluate(name, json!({})), PolicyDecision::Allow, "{name}");
        }
        assert_eq!(asks("mcp__gh__search_all"), "calls MCP server `gh`");
        assert_eq!(asks("mcp__docs2__read"), "calls MCP server `docs2`");
        asks("mcp__docs");

        let secret = json!({ "q": "ghp_1234567890abcdefghij12345" });
        assert!(matches!(
            evaluate("mcp__docs__read", secret),
            PolicyDecision::RequireApproval { reason } if reason.contains("secret")
        ));
    }

    #[test]
    fn blocks_path_traversal_and_dotenv_files() {
        let engine = EnterprisePolicyEngine::default();
        let tmp = std::env::temp_dir().join("harness_policy_test_ws");
        let _ = std::fs::create_dir_all(&tmp);

        let escape_call = ToolCall {
            id: "1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"../../etc/passwd"}"#.into(),
            item_id: None,
            extra: None,
        };
        assert!(matches!(
            engine.evaluate(&escape_call, &tmp),
            PolicyDecision::Deny { .. }
        ));

        let dotenv_call = ToolCall {
            id: "2".into(),
            name: "read_file".into(),
            arguments: r#"{"path":".env"}"#.into(),
            item_id: None,
            extra: None,
        };
        assert!(matches!(
            engine.evaluate(&dotenv_call, &tmp),
            PolicyDecision::Deny { .. }
        ));

        #[cfg(unix)]
        {
            let link = tmp.join("escape");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink("/usr", &link).unwrap();
            let through_link = json!({ "path": "escape/missing/file" }).to_string();
            let call = ToolCall {
                arguments: through_link,
                ..escape_call.clone()
            };
            assert!(matches!(
                engine.evaluate(&call, &tmp),
                PolicyDecision::Deny { .. }
            ));
        }

        let example_call = ToolCall {
            id: "3".into(),
            name: "read_file".into(),
            arguments: r#"{"path":".env.example"}"#.into(),
            item_id: None,
            extra: None,
        };
        assert_eq!(engine.evaluate(&example_call, &tmp), PolicyDecision::Allow);
    }

    #[test]
    fn requires_approval_for_destructive_bash_and_denies_ssh_scrape() {
        let engine = EnterprisePolicyEngine::default();
        let ws = Path::new("/tmp");

        let force_push = ToolCall {
            id: "1".into(),
            name: "bash".into(),
            arguments: r#"{"command":"git push --force origin main"}"#.into(),
            item_id: None,
            extra: None,
        };
        assert!(matches!(
            engine.evaluate(&force_push, ws),
            PolicyDecision::RequireApproval { .. }
        ));

        let ssh_steal = ToolCall {
            id: "2".into(),
            name: "bash".into(),
            arguments: r#"{"command":"cat ~/.ssh/id_ed25519"}"#.into(),
            item_id: None,
            extra: None,
        };
        assert!(matches!(
            engine.evaluate(&ssh_steal, ws),
            PolicyDecision::Deny { .. }
        ));
    }

    fn evaluate(engine: &EnterprisePolicyEngine, name: &str, args: serde_json::Value) -> String {
        let call = ToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: args.to_string(),
            item_id: None,
            extra: None,
        };
        match engine.evaluate(&call, Path::new("/tmp")) {
            PolicyDecision::Allow => "allow".into(),
            PolicyDecision::RequireApproval { reason } => format!("ask: {reason}"),
            PolicyDecision::Deny { reason } => format!("deny: {reason}"),
        }
    }

    #[test]
    fn web_requests_never_carry_secrets() {
        let engine = EnterprisePolicyEngine::default();
        let key = "sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456";
        let encoded = key.replace('-', "%2D");
        for (tool, args) in [
            (
                "web_fetch",
                json!({ "url": format!("https://docs.rs/?q={key}") }),
            ),
            (
                "web_fetch",
                json!({ "url": format!("https://docs.rs/?q={encoded}") }),
            ),
            ("web_search", json!({ "query": format!("what is {key}") })),
        ] {
            assert!(evaluate(&engine, tool, args).starts_with("deny: request contains"));
        }
        assert_eq!(
            evaluate(&engine, "web_search", json!({ "query": "tokio select" })),
            "allow"
        );
        assert_eq!(
            evaluate(
                &engine,
                "web_fetch",
                json!({ "url": "https://docs.rs/tokio" })
            ),
            "allow"
        );
        assert!(evaluate(&engine, "web_fetch", json!({ "url": "/tokio" })).starts_with("deny"));
        assert!(evaluate(&engine, "web_fetch", json!({})).starts_with("deny"));
    }

    #[test]
    fn bash_network_follows_the_configured_access() {
        let engine = |bash_network, bash_network_enforced| {
            EnterprisePolicyEngine::new(PolicyConfig {
                bash_network,
                bash_network_enforced,
                ..PolicyConfig::default()
            })
        };
        let online = json!({ "command": "cargo add serde", "network": true });
        let curl = json!({ "command": "curl https://example.com" });
        let local = json!({ "command": "ls src" });

        let ask = engine(NetworkAccess::Ask, true);
        assert_eq!(
            evaluate(&ask, "bash", online.clone()),
            "ask: `cargo add` is not on the known-safe list; command requests network access"
        );
        // The sandbox blocks the network, so only the command itself needs approval.
        assert!(!evaluate(&ask, "bash", curl.clone()).contains("network"));
        assert_eq!(evaluate(&ask, "bash", local.clone()), "allow");

        let unenforced = engine(NetworkAccess::Ask, false);
        assert!(evaluate(&unenforced, "bash", curl.clone()).ends_with("use the network"));
        assert_eq!(evaluate(&unenforced, "bash", local), "allow");

        let deny = engine(NetworkAccess::Deny, true);
        assert!(evaluate(&deny, "bash", online.clone()).starts_with("deny"));
        assert_eq!(
            evaluate(&engine(NetworkAccess::Allow, true), "bash", online),
            "ask: `cargo add` is not on the known-safe list"
        );

        let both = json!({ "command": "sudo apt update", "network": true });
        assert!(evaluate(&ask, "bash", both.clone()).ends_with("; command requests network access"));
        assert!(evaluate(&deny, "bash", both).starts_with("deny"));

        let hidden = json!({ "command": "rm -rf build; sudo reboot" });
        let reasons = evaluate(&ask, "bash", hidden);
        assert!(reasons.contains("rm -rf") && reasons.contains("sudo"));
    }

    #[test]
    fn risky_spellings_keep_their_own_reason() {
        let engine = EnterprisePolicyEngine::default();
        for (command, expected) in [
            ("rm -fr build", "recursive deletion"),
            ("rm -r -f build", "recursive deletion"),
            ("rm build -R", "recursive deletion"),
            ("git push -f", "force-pushing"),
            ("git -C x push origin +main", "force-pushing"),
            ("terraform -chdir=infra destroy", "infrastructure mutation"),
            ("kubectl -n prod delete pod x", "cluster mutation"),
        ] {
            let verdict = evaluate(&engine, "bash", json!({ "command": command }));
            assert!(verdict.contains(expected), "{command}: {verdict}");
        }
        let push = evaluate(&engine, "bash", json!({ "command": "git push origin x" }));
        assert!(!push.contains("force"), "{push}");
        let root = evaluate(&engine, "bash", json!({ "command": "rm -fr /" }));
        assert!(root.starts_with("deny"), "{root}");
    }

    #[test]
    fn harness_state_and_git_metadata_are_guarded() {
        let engine = EnterprisePolicyEngine::new(PolicyConfig {
            protected_paths: vec!["/tmp/audit".into()],
            ..PolicyConfig::default()
        });
        for tool in ["read_file", "write_file"] {
            let state = evaluate(&engine, tool, json!({ "path": "audit/state.db" }));
            assert!(state.starts_with("deny"), "{tool}: {state}");
        }
        let hook = json!({ "path": ".git/config" });
        assert!(evaluate(&engine, "write_file", hook.clone()).starts_with("ask"));
        assert_eq!(evaluate(&engine, "read_file", hook), "allow");
        let cat = evaluate(&engine, "bash", json!({ "command": "cat .env" }));
        assert!(cat.starts_with("deny"), "{cat}");
    }

    #[test]
    fn redacts_secrets_inside_json_arguments() {
        let redactor = SecretRedactor::new();
        let raw = json!({ "a": ["x\nAKIAIOSFODNN7EXAMPLE"], "n": 1 }).to_string();
        let clean: serde_json::Value = serde_json::from_str(&redactor.redact_json(&raw)).unwrap();
        assert_eq!(
            clean,
            json!({ "a": ["x\n[REDACTED:AWS_ACCESS_KEY]"], "n": 1 })
        );
        assert_eq!(redactor.redact_json(r#"{ "a":  1 }"#), r#"{ "a":  1 }"#);
    }
}
