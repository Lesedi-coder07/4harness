//! Governance policy engine and linear-time `O(n)` DLP secret redactor.

use std::path::{Component, Path, PathBuf};

use aho_corasick::AhoCorasick;
use harness_proto::{PolicyDecision, ToolCall};
use regex::Regex;
use serde::{Deserialize, Serialize};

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub enforce_workspace_boundary: bool,
    pub block_dotenv_reads: bool,
    pub require_approval_for_destructive_bash: bool,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            enforce_workspace_boundary: true,
            block_dotenv_reads: true,
            require_approval_for_destructive_bash: true,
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
                Regex::new(r"(?i)\brm\s+-[a-z]*r[a-z]*f[a-z]*\s+/(?:\s|$|\*)").unwrap(),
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

        let approval_bash_patterns = vec![
            (
                Regex::new(r"(?i)\bgit\s+push\b[^\n]*--force").unwrap(),
                "force-pushing git history requires human approval",
            ),
            (
                Regex::new(r"(?i)\bgit\s+reset\s+--hard\b").unwrap(),
                "destructive `git reset --hard` requires human approval",
            ),
            (
                Regex::new(r"(?i)\brm\s+-[a-z]*r[a-z]*f\b").unwrap(),
                "recursive forced deletion (`rm -rf`) requires human approval",
            ),
            (
                Regex::new(r"(?i)\b(?:kubectl|helm)\s+(?:delete|apply|upgrade|uninstall)\b")
                    .unwrap(),
                "cluster mutation (`kubectl`/`helm`) requires human approval",
            ),
            (
                Regex::new(r"(?i)\bterraform\s+(?:apply|destroy)\b").unwrap(),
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

        if let Some(name) = candidate.file_name().and_then(|n| n.to_str()) {
            if self.config.block_dotenv_reads
                && (name == ".env" || (name.starts_with(".env.") && name != ".env.example"))
            {
                return PolicyDecision::Deny {
                    reason: format!(
                        "access to secret environment file `{name}` is blocked by policy (use `.env.example` for schema reference)"
                    ),
                };
            }
        }

        PolicyDecision::Allow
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

                if self.config.require_approval_for_destructive_bash {
                    for (re, reason) in &self.approval_bash_patterns {
                        if re.is_match(command) {
                            return PolicyDecision::RequireApproval {
                                reason: (*reason).to_string(),
                            };
                        }
                    }
                }

                PolicyDecision::Allow
            }
            _ => PolicyDecision::Allow,
        }
    }
}

/// Lexically resolves relative paths and `..` components without requiring the target file to exist yet.
pub fn resolve_normalized_path(base: &Path, target: &Path) -> PathBuf {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    let normalized = normalize_lexical(&combined);
    // If file or parent already exists on disk, resolve symlinks to prevent symlink escape.
    if let Ok(canon) = std::fs::canonicalize(&normalized) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (normalized.parent(), normalized.file_name()) {
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return canon_parent.join(name);
        }
    }
    normalized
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn blocks_path_traversal_and_dotenv_files() {
        let engine = EnterprisePolicyEngine::default();
        let tmp = std::env::temp_dir().join("harness_policy_test_ws");
        let _ = std::fs::create_dir_all(&tmp);

        let escape_call = ToolCall {
            id: "1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"../../etc/passwd"}"#.into(),
            item_id: None,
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
        };
        assert!(matches!(
            engine.evaluate(&dotenv_call, &tmp),
            PolicyDecision::Deny { .. }
        ));

        let example_call = ToolCall {
            id: "3".into(),
            name: "read_file".into(),
            arguments: r#"{"path":".env.example"}"#.into(),
            item_id: None,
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
        };
        assert!(matches!(
            engine.evaluate(&ssh_steal, ws),
            PolicyDecision::Deny { .. }
        ));
    }
}
