//! Where 4Harness keeps its own state: the session database and the daemon's token.
//!
//! Both live in the user's config directory, not the workspace, so the agent cannot edit its
//! own audit log or read the token that approves its actions.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use harness_storage::SqliteEventStore;
use sha2::{Digest, Sha256};

/// Overrides the generated daemon token.
pub const TOKEN_ENV: &str = "HARNESS_SERVER_TOKEN";
const MIN_TOKEN_LEN: usize = 16;

/// The session database for `workspace`, copied from its old location inside the workspace if
/// that is the only one there is.
pub fn default_db_path(config_dir: Option<&Path>, workspace: &Path) -> Result<PathBuf> {
    let dir = config_dir
        .context("no home directory to keep the session database in; pass --db")?
        .join("state");
    create_private_dir(&dir)?;
    let hash = hex::encode(Sha256::digest(workspace.as_os_str().as_encoded_bytes()));
    let name: String = workspace
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let path = dir.join(format!("{name}-{}.db", &hash[..12]));

    let legacy = workspace.join(".harness").join("state.db");
    if !path.exists() && legacy.is_file() {
        SqliteEventStore::copy(&legacy, &path)
            .with_context(|| format!("failed to copy sessions from {}", legacy.display()))?;
        eprintln!(
            "Copied this project's sessions to {}\nThe old copy at {} is no longer used.",
            path.display(),
            legacy.display()
        );
    }
    Ok(path)
}

/// Everything the agent's tools must stay away from.
pub fn protected_paths(config_dir: Option<&Path>, db_path: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = config_dir.map(Path::to_path_buf).into_iter().collect();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = db_path.as_os_str().to_owned();
        path.push(suffix);
        paths.push(std::path::absolute(&path).unwrap_or_else(|_| path.into()));
    }
    paths
}

/// The daemon's token and where it came from. Generated once and reused.
pub fn server_token(
    config_dir: Option<&Path>,
    from_env: Option<String>,
) -> Result<(String, String)> {
    let (token, source) = match from_env.filter(|t| !t.is_empty()) {
        Some(token) => (token, format!("${TOKEN_ENV}")),
        None => {
            let dir = config_dir.with_context(|| format!("no home directory; set {TOKEN_ENV}"))?;
            create_private_dir(dir)?;
            let path = dir.join("serve-token");
            if !path.exists() {
                let token = uuid::Uuid::new_v4().simple().to_string()
                    + &uuid::Uuid::new_v4().simple().to_string();
                write_private_file(&path, &token)
                    .with_context(|| format!("failed to write {}", path.display()))?;
            }
            let token = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            (token, path.display().to_string())
        }
    };
    let token = token.trim().to_string();
    if token.len() < MIN_TOKEN_LEN {
        bail!("the daemon token in {source} is shorter than {MIN_TOKEN_LEN} characters");
    }
    Ok((token, source))
}

fn create_private_dir(dir: &Path) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .with_context(|| format!("failed to create {}", dir.display()))
}

fn write_private_file(path: &Path, content: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(content.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_storage::EventStore;

    #[tokio::test]
    async fn sessions_move_out_of_the_workspace() {
        let config = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let legacy = ws.path().join(".harness/state.db");
        let old = SqliteEventStore::open(&legacy).unwrap();
        old.create_session("s", "/ws", "m", None).await.unwrap();

        let path = default_db_path(Some(config.path()), ws.path()).unwrap();
        assert!(path.starts_with(config.path()));
        let store = SqliteEventStore::open(&path).unwrap();
        assert_eq!(store.verify_session_chain("s").await.unwrap(), 1);
        assert!(legacy.exists());

        // Later runs keep using the new database.
        store.create_session("t", "/ws", "m", None).await.unwrap();
        assert_eq!(
            default_db_path(Some(config.path()), ws.path()).unwrap(),
            path
        );
        assert!(store.session_exists("t").await.unwrap());

        let other = tempfile::tempdir().unwrap();
        assert_ne!(
            default_db_path(Some(config.path()), other.path()).unwrap(),
            path
        );
        assert!(default_db_path(None, ws.path()).is_err());
    }

    #[test]
    fn the_daemon_token_is_private_and_stable() {
        let dir = tempfile::tempdir().unwrap();
        let (token, source) = server_token(Some(dir.path()), None).unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(server_token(Some(dir.path()), None).unwrap().0, token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&source).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let given = "0123456789abcdef".to_string();
        assert_eq!(server_token(None, Some(given.clone())).unwrap().0, given);
        assert!(server_token(Some(dir.path()), Some("short".into())).is_err());
    }
}
