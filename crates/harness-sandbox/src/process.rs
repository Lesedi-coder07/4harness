//! Keeps a command's child processes from outliving it.
//!
//! Each command leads its own process group, so killing the group also stops whatever the shell
//! started. A process that moves itself to another session is not covered.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// Kills the process group on drop unless the command [`finished`](Self::finished).
pub struct CommandGroup(Option<u32>);

impl CommandGroup {
    /// `leader` must be the ID of a child that leads its own process group and is not reaped yet.
    pub fn new(leader: Option<u32>) -> Self {
        if let Some(id) = leader {
            RUNNING.lock().expect("process lock poisoned").insert(id);
        }
        Self(leader)
    }

    pub fn finished(mut self) {
        if let Some(id) = self.0.take() {
            RUNNING.lock().expect("process lock poisoned").remove(&id);
        }
    }
}

impl Drop for CommandGroup {
    fn drop(&mut self) {
        if let Some(id) = self.0.take() {
            kill_group(id);
            RUNNING.lock().expect("process lock poisoned").remove(&id);
        }
    }
}

/// Stops every running command. Call it before exiting on a signal: the terminal signals only
/// the foreground process group, which commands are not part of.
pub fn kill_running_commands() {
    for id in RUNNING.lock().expect("process lock poisoned").iter() {
        kill_group(*id);
    }
}

/// Gives commands that are already stopping up to `grace` to finish, then kills the rest.
pub async fn stop_running_commands(grace: Duration) {
    let idle = async {
        while !RUNNING.lock().expect("process lock poisoned").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let _ = tokio::time::timeout(grace, idle).await;
    kill_running_commands();
}

#[cfg(unix)]
fn kill_group(leader: u32) {
    if let Ok(id) = libc::pid_t::try_from(leader) {
        // SAFETY: `killpg` only takes integers. `id` is a child's process ID, so it is above 1.
        unsafe { libc::killpg(id, libc::SIGKILL) };
    }
}

#[cfg(not(unix))]
fn kill_group(_leader: u32) {}

/// Waits for a signal that should end the program and returns its number. Signals the parent
/// process chose to ignore, as `nohup` does, stay ignored.
#[cfg(unix)]
pub async fn termination_signal() -> i32 {
    async fn wait(number: i32) -> i32 {
        use tokio::signal::unix::{signal, SignalKind};
        // SAFETY: with a null `act`, `sigaction` only writes the current action to `current`.
        let ignored = unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            libc::sigaction(number, std::ptr::null(), &mut current) == 0
                && current.sa_sigaction == libc::SIG_IGN
        };
        match signal(SignalKind::from_raw(number)) {
            Ok(mut stream) if !ignored => {
                stream.recv().await;
                number
            }
            _ => std::future::pending().await,
        }
    }
    tokio::select! {
        n = wait(libc::SIGINT) => n,
        n = wait(libc::SIGTERM) => n,
        n = wait(libc::SIGHUP) => n,
    }
}

#[cfg(not(unix))]
pub async fn termination_signal() -> i32 {
    match tokio::signal::ctrl_c().await {
        Ok(()) => 2,
        Err(_) => std::future::pending().await,
    }
}
