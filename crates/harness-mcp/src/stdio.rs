//! Runs a stdio server and makes sure that it does not outlive its connection.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harness_sandbox::CommandGroup;
use tokio::io::AsyncReadExt;
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// How long a server gets to exit after its stdin closes.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// How much of the end of stderr is kept to explain a failed start.
const KEPT_OUTPUT: usize = 2000;

pub struct Command {
    /// Run without a shell.
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// The complete environment; nothing else is inherited.
    pub env: Vec<(String, String)>,
}

/// Stops the server when dropped.
pub(crate) struct Process {
    _stop: oneshot::Sender<()>,
    output: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Command {
    pub(crate) fn spawn(&self) -> Result<(Process, ChildStdout, ChildStdin), String> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Launchers such as `npx` run the server as their own child.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .spawn()
            .map_err(|err| format!("could not run `{}`: {err}", self.program.display()))?;
        let group = CommandGroup::new(child.id());
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");

        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(async move {
            // The child is not reaped before this, so its process ID cannot be reused.
            let _ = stopped.await;
            let _ = tokio::time::timeout(EXIT_GRACE, child.wait()).await;
            drop(group);
            let _ = child.wait().await;
        });
        let output = Arc::default();
        let reader = tokio::spawn(keep_end(stderr, Arc::clone(&output)));
        let process = Process {
            _stop: stop,
            output,
            reader,
        };
        Ok((process, stdout, stdin))
    }
}

/// Reads all of stderr, so that the server never blocks on it, and keeps the end.
async fn keep_end(mut stderr: ChildStderr, output: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0; 1024];
    while let Ok(n @ 1..) = stderr.read(&mut chunk).await {
        let mut kept = output.lock().expect("output lock poisoned");
        kept.extend_from_slice(&chunk[..n]);
        let excess = kept.len().saturating_sub(KEPT_OUTPUT);
        kept.drain(..excess);
    }
}

impl Process {
    /// Stops the server and returns the end of what it printed to stderr.
    pub(crate) async fn last_output(mut self) -> String {
        // A server that failed has usually exited, which ends the reader.
        let _ = tokio::time::timeout(Duration::from_millis(200), &mut self.reader).await;
        let kept = self.output.lock().expect("output lock poisoned");
        crate::printable(&String::from_utf8_lossy(&kept))
    }
}
