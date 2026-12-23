//! Short-lived bearer tokens from an operator-configured command, such as `az`, `gcloud`,
//! or `cat` on a mounted secret. Covers any identity provider without linking its SDK.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;

use crate::{ProviderError, TokenRefresher};

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct CommandTokenRefresher {
    /// Program and arguments, run without a shell.
    pub argv: Vec<String>,
    /// How long a printed token is reused before the command runs again.
    pub ttl: Duration,
    /// Where the command runs. Never the workspace: many tools load code or settings from the
    /// current directory, and the workspace may be an untrusted repository.
    pub cwd: PathBuf,
    /// Variables to withhold because an untrusted project set them.
    pub withheld_env: Vec<String>,
}

#[async_trait]
impl TokenRefresher for CommandTokenRefresher {
    async fn fetch_token(&self) -> Result<(String, Duration), ProviderError> {
        let fail = |why: String| {
            let program = self.argv.first().map_or("", String::as_str);
            ProviderError::MissingCredentials(format!("token command `{program}` {why}"))
        };
        let (program, args) = self
            .argv
            .split_first()
            .ok_or_else(|| fail("is empty".into()))?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        for key in &self.withheld_env {
            command.env_remove(key);
        }
        let output = tokio::time::timeout(TIMEOUT, command.output())
            .await
            .map_err(|_| fail(format!("did not finish in {}s", TIMEOUT.as_secs())))?
            .map_err(|err| fail(format!("could not run: {err}")))?;
        if !output.status.success() {
            // Only stderr: a failing command may still have printed a token to stdout.
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail: String = stderr.trim().chars().take(300).collect();
            return Err(fail(format!("failed ({}): {detail}", output.status)));
        }
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if token.is_empty() || token.contains(char::is_whitespace) {
            return Err(fail("must print exactly one token".into()));
        }
        Ok((token, self.ttl))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> CommandTokenRefresher {
        CommandTokenRefresher {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            ttl: Duration::from_secs(300),
            cwd: std::env::temp_dir(),
            withheld_env: vec!["PATH".into()],
        }
    }

    #[tokio::test]
    async fn returns_the_printed_token() {
        let (token, ttl) = sh("echo tok-1").fetch_token().await.unwrap();
        assert_eq!((token.as_str(), ttl.as_secs()), ("tok-1", 300));
    }

    #[tokio::test]
    async fn failures_never_reveal_stdout() {
        let err = sh("echo tok-secret; echo 'please log in' >&2; exit 3")
            .fetch_token()
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("please log in"), "{err}");
        assert!(!err.contains("tok-secret"), "{err}");

        let err = sh("echo two words").fetch_token().await.unwrap_err();
        assert!(!err.to_string().contains("two words"), "{err}");
    }

    #[tokio::test]
    async fn withholds_project_variables() {
        // `env` prints PATH only if it was inherited; sh may define it without exporting.
        let refresher =
            sh("if /usr/bin/env | /usr/bin/grep -q ^PATH=; then echo leaked; else echo clean; fi");
        assert_eq!(refresher.fetch_token().await.unwrap().0, "clean");
    }
}
