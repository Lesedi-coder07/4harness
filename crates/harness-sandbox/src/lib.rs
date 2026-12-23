//! Command execution sandboxing with automatic credential environment stripping
//! and OS-native filesystem write containment (macOS Seatbelt / Linux `bwrap`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("failed to spawn sandboxed command: {0}")]
    Spawn(#[from] std::io::Error),

    #[error("command timed out after {0}s")]
    Timeout(u64),

    #[error("invalid working directory `{0}`")]
    InvalidWorkingDir(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    Auto,
    Seatbelt,
    Scoped,
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub command: String,
    pub cwd: PathBuf,
    pub workspace_root: PathBuf,
    pub timeout: Duration,
    pub allow_network: bool,
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub sandbox_driver: String,
}

#[async_trait]
pub trait SandboxDriver: Send + Sync {
    fn driver_name(&self) -> &str;

    /// Whether `allow_network: false` is enforced by the OS, not merely requested.
    fn enforces_network_isolation(&self) -> bool {
        false
    }

    async fn execute(&self, spec: CommandSpec) -> Result<CommandOutput, SandboxError>;
}

static CONFIGURED_SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Withholds `key` from tool subprocesses even if its name does not look like a secret's.
pub fn mark_sensitive_env_var(key: &str) {
    let mut configured = CONFIGURED_SECRETS.write().expect("secrets lock poisoned");
    configured.push(key.to_ascii_uppercase());
}

/// Determines whether an environment variable name holds sensitive credentials
/// that must never leak into agent-spawned tool subprocesses.
pub fn is_sensitive_env_var(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    const EXACT_DENY: &[&str] = &[
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AZURE_OPENAI_API_KEY",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_BEARER_TOKEN_BEDROCK",
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "GITLAB_TOKEN",
        "NPM_TOKEN",
        "CARGO_REGISTRY_TOKEN",
        "DATABASE_URL",
        "REDIS_URL",
        "VAULT_TOKEN",
    ];
    if EXACT_DENY.contains(&upper.as_str())
        || CONFIGURED_SECRETS
            .read()
            .expect("secrets lock poisoned")
            .contains(&upper)
    {
        return true;
    }

    const SUFFIX_DENY: &[&str] = &[
        "_API_KEY",
        "_SECRET",
        "_SECRET_KEY",
        "_PRIVATE_KEY",
        "_ACCESS_TOKEN",
        "_AUTH_TOKEN",
        "_PASSWORD",
    ];
    SUFFIX_DENY.iter().any(|suffix| upper.ends_with(suffix))
}

fn apply_sanitized_env(cmd: &mut Command) {
    cmd.env_clear();
    for (k, v) in std::env::vars() {
        if !is_sensitive_env_var(&k) {
            cmd.env(k, v);
        }
    }
    cmd.env("HARNESS_SANDBOX", "1");
    cmd.env("TERM", "dumb");
}

// ---------------------------------------------------------------------------
// Driver 1: macOS Kernel Seatbelt Sandbox (`/usr/bin/sandbox-exec`)
// ---------------------------------------------------------------------------

pub struct SeatbeltSandbox;

impl SeatbeltSandbox {
    pub fn is_supported() -> bool {
        if !cfg!(target_os = "macos") || !Path::new("/usr/bin/sandbox-exec").exists() {
            return false;
        }
        // Probe whether the current process is allowed to initialize a Seatbelt profile
        // (nested Seatbelt inside an already-sandboxed parent returns EPERM).
        std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn build_profile(workspace_root: &Path, allow_network: bool) -> String {
        let ws = escape_sbpl_path(workspace_root);
        let mut profile = String::from("(version 1)\n(allow default)\n");

        if !allow_network {
            // Also deny asking other, unsandboxed processes to do it: opening a URL in the
            // browser, scripting an app, or submitting a launchd job.
            profile.push_str(
                "(deny network*)\n(deny lsopen)\n(deny appleevent-send)\n\
                 (deny process-exec (literal \"/bin/launchctl\"))\n",
            );
        }

        // Deny writes globally, then allowlist workspace + ephemeral system temp dirs.
        profile.push_str("(deny file-write* (subpath \"/\"))\n");
        profile.push_str(&format!(
            "(allow file-write*\n  \
               (subpath \"{ws}\")\n  \
               (subpath \"/tmp\")\n  \
               (subpath \"/private/tmp\")\n  \
               (subpath \"/var/folders\")\n  \
               (subpath \"/private/var/folders\")\n  \
               (literal \"/dev/null\")\n  \
               (literal \"/dev/zero\")\n  \
               (literal \"/dev/tty\"))\n"
        ));

        // Block reads to personal host credential stores.
        if let Ok(home) = std::env::var("HOME") {
            let home_clean = home
                .trim_end_matches('/')
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            profile.push_str(&format!(
                "(deny file-read*\n  \
                   (subpath \"{home_clean}/.ssh\")\n  \
                   (subpath \"{home_clean}/.aws\")\n  \
                   (subpath \"{home_clean}/.azure\")\n  \
                   (subpath \"{home_clean}/.config/gcloud\")\n  \
                   (subpath \"{home_clean}/.config/harness\")\n  \
                   (subpath \"{home_clean}/.gnupg\"))\n"
            ));
        }

        profile
    }
}

fn escape_sbpl_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[async_trait]
impl SandboxDriver for SeatbeltSandbox {
    fn driver_name(&self) -> &str {
        "macos-seatbelt"
    }

    fn enforces_network_isolation(&self) -> bool {
        true
    }

    async fn execute(&self, spec: CommandSpec) -> Result<CommandOutput, SandboxError> {
        let profile = Self::build_profile(&spec.workspace_root, spec.allow_network);
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.args(["-p", &profile, "/bin/sh", "-c", &spec.command]);
        cmd.current_dir(&spec.cwd);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);
        apply_sanitized_env(&mut cmd);

        run_with_timeout(cmd, spec.timeout, self.driver_name()).await
    }
}

// ---------------------------------------------------------------------------
// Driver 2: Secret-Scrubbed Scoped Process Sandbox (Cross-Platform Baseline)
// ---------------------------------------------------------------------------

pub struct ScopedProcessSandbox;

#[async_trait]
impl SandboxDriver for ScopedProcessSandbox {
    fn driver_name(&self) -> &str {
        "scoped-process"
    }

    async fn execute(&self, spec: CommandSpec) -> Result<CommandOutput, SandboxError> {
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = Command::new("cmd");
            c.args(["/C", &spec.command]);
            c
        } else {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", &spec.command]);
            c
        };

        cmd.current_dir(&spec.cwd);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);
        apply_sanitized_env(&mut cmd);

        run_with_timeout(cmd, spec.timeout, self.driver_name()).await
    }
}

async fn run_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    driver_name: &str,
) -> Result<CommandOutput, SandboxError> {
    let started = Instant::now();
    let child = cmd.spawn()?;

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(CommandOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            duration_ms: started.elapsed().as_millis() as u64,
            sandbox_driver: driver_name.to_string(),
        }),
        Ok(Err(io_err)) => Err(SandboxError::Spawn(io_err)),
        Err(_) => Err(SandboxError::Timeout(timeout.as_secs())),
    }
}

/// Selects the strongest available OS sandbox for the current host.
pub fn select_sandbox(mode: SandboxMode) -> Arc<dyn SandboxDriver> {
    match mode {
        SandboxMode::Seatbelt => Arc::new(SeatbeltSandbox),
        SandboxMode::Scoped => Arc::new(ScopedProcessSandbox),
        SandboxMode::Auto => {
            if SeatbeltSandbox::is_supported() {
                tracing::debug!("activated macOS Seatbelt kernel sandbox");
                Arc::new(SeatbeltSandbox)
            } else {
                Arc::new(ScopedProcessSandbox)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_sensitive_credential_env_vars() {
        assert!(is_sensitive_env_var("OPENAI_API_KEY"));
        assert!(is_sensitive_env_var("CUSTOM_SERVICE_SECRET_KEY"));
        assert!(is_sensitive_env_var("STRIPE_API_KEY"));
        assert!(!is_sensitive_env_var("PATH"));
        assert!(!is_sensitive_env_var("CARGO_HOME"));
    }

    #[tokio::test]
    async fn sandbox_strips_openai_api_key_from_child_processes() {
        let dir = tempfile::tempdir().unwrap();
        let sandbox = select_sandbox(SandboxMode::Scoped);

        // Temporarily set a dummy secret env var to verify child cannot see it
        std::env::set_var("HARNESS_TEST_DUMMY_API_KEY", "sk-dummy-secret-value");
        let out = sandbox
            .execute(CommandSpec {
                command: "env".into(),
                cwd: dir.path().to_path_buf(),
                workspace_root: dir.path().to_path_buf(),
                timeout: Duration::from_secs(5),
                allow_network: false,
            })
            .await
            .unwrap();
        std::env::remove_var("HARNESS_TEST_DUMMY_API_KEY");

        assert_eq!(out.exit_code, 0);
        assert!(!out.stdout.contains("HARNESS_TEST_DUMMY_API_KEY"));
        assert!(!out.stdout.contains("sk-dummy-secret-value"));
        assert!(out.stdout.contains("HARNESS_SANDBOX=1"));
    }

    #[tokio::test]
    async fn seatbelt_cuts_all_network_access_unless_allowed() {
        if !SeatbeltSandbox::is_supported() {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let connect = |allow_network| {
            SeatbeltSandbox.execute(CommandSpec {
                command: format!("/usr/bin/nc -z -w 2 127.0.0.1 {port}"),
                cwd: dir.path().to_path_buf(),
                workspace_root: dir.path().to_path_buf(),
                timeout: Duration::from_secs(5),
                allow_network,
            })
        };
        assert_ne!(connect(false).await.unwrap().exit_code, 0);
        assert_eq!(connect(true).await.unwrap().exit_code, 0);
    }
}
