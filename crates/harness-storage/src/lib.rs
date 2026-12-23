//! Event-sourced persistence layer (`EventStore` trait + `SqliteEventStore` in WAL mode)
//! with SHA-256 cryptographic chain verification and crash-safe history reconstruction.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use harness_proto::{
    verify_hash_chain, ApprovalRequest, EventEnvelope, Message, SessionEvent, SessionId,
    SessionStatus, SessionSummary, GENESIS_HASH,
};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("session `{0}` not found")]
    SessionNotFound(String),

    #[error("audit chain integrity failure for session `{session_id}`: {reason}")]
    IntegrityViolation { session_id: String, reason: String },
}

#[async_trait]
pub trait EventStore: Send + Sync {
    async fn create_session(
        &self,
        session_id: &str,
        workspace_root: &str,
        model: &str,
        system_prompt: Option<&str>,
    ) -> Result<EventEnvelope, StorageError>;

    async fn session_exists(&self, session_id: &str) -> Result<bool, StorageError>;

    async fn get_session_summary(&self, session_id: &str) -> Result<SessionSummary, StorageError>;

    async fn update_session_model(&self, session_id: &str, model: &str)
        -> Result<(), StorageError>;

    async fn list_sessions(&self, limit: usize) -> Result<Vec<SessionSummary>, StorageError>;

    async fn append_event(
        &self,
        session_id: &str,
        event: SessionEvent,
    ) -> Result<EventEnvelope, StorageError>;

    async fn load_events(&self, session_id: &str) -> Result<Vec<EventEnvelope>, StorageError>;

    async fn save_pending_approval(&self, approval: &ApprovalRequest) -> Result<(), StorageError>;

    async fn take_pending_approval(
        &self,
        session_id: &str,
        approval_id: &str,
    ) -> Result<Option<ApprovalRequest>, StorageError>;

    async fn list_pending_approvals(
        &self,
        session_id: &str,
    ) -> Result<Vec<ApprovalRequest>, StorageError>;

    async fn verify_session_chain(&self, session_id: &str) -> Result<usize, StorageError>;
}

#[derive(Clone)]
pub struct SqliteEventStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteEventStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.initialize_schema()?;
        Ok(store)
    }

    pub fn in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.initialize_schema()?;
        Ok(store)
    }

    fn initialize_schema(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS sessions (
                session_id TEXT PRIMARY KEY,
                workspace_root TEXT NOT NULL,
                model TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_events (
                session_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                event_id TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                prev_hash TEXT NOT NULL,
                event_hash TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                PRIMARY KEY (session_id, seq),
                FOREIGN KEY (session_id) REFERENCES sessions(session_id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS pending_approvals (
                approval_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY (session_id) REFERENCES sessions(session_id) ON DELETE CASCADE
            );
            ",
        )?;
        Ok(())
    }

    fn append_event_sync(
        conn: &Connection,
        session_id: &str,
        event: SessionEvent,
    ) -> Result<EventEnvelope, StorageError> {
        let last: Option<(u64, String)> = conn
            .query_row(
                "SELECT seq, event_hash FROM session_events WHERE session_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![session_id],
                |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, String>(1)?)),
            )
            .optional()?;

        let (next_seq, prev_hash) = match last {
            Some((seq, hash)) => (seq + 1, hash),
            None => (1, GENESIS_HASH.to_string()),
        };

        let envelope = EventEnvelope::new(next_seq, session_id.to_string(), prev_hash, event);
        let payload_json = serde_json::to_string(&envelope.event)?;
        let ts_str = envelope.timestamp.to_rfc3339();

        conn.execute(
            "INSERT INTO session_events (session_id, seq, event_id, timestamp, prev_hash, event_hash, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session_id,
                envelope.seq as i64,
                envelope.event_id,
                ts_str,
                envelope.prev_hash,
                envelope.event_hash,
                payload_json
            ],
        )?;

        conn.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE session_id = ?2",
            params![ts_str, session_id],
        )?;

        Ok(envelope)
    }
}

#[async_trait]
impl EventStore for SqliteEventStore {
    async fn create_session(
        &self,
        session_id: &str,
        workspace_root: &str,
        model: &str,
        system_prompt: Option<&str>,
    ) -> Result<EventEnvelope, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO sessions (session_id, workspace_root, model, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, workspace_root, model, now, now],
        )?;

        Self::append_event_sync(
            &conn,
            session_id,
            SessionEvent::SessionCreated {
                workspace_root: workspace_root.to_string(),
                model: model.to_string(),
                system_prompt: system_prompt.map(ToOwned::to_owned),
            },
        )
    }

    async fn session_exists(&self, session_id: &str) -> Result<bool, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    async fn get_session_summary(&self, session_id: &str) -> Result<SessionSummary, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let row = conn
            .query_row(
                "SELECT s.session_id, s.workspace_root, s.model, s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM session_events e WHERE e.session_id = s.session_id),
                        (SELECT COUNT(*) FROM pending_approvals p WHERE p.session_id = s.session_id)
                 FROM sessions s
                 WHERE s.session_id = ?1",
                params![session_id],
                |r| {
                    let sid: String = r.get(0)?;
                    let ws: String = r.get(1)?;
                    let model: String = r.get(2)?;
                    let created_s: String = r.get(3)?;
                    let updated_s: String = r.get(4)?;
                    let count: i64 = r.get(5)?;
                    let pending: i64 = r.get(6)?;
                    Ok((sid, ws, model, created_s, updated_s, count, pending))
                },
            )
            .optional()?
            .ok_or_else(|| StorageError::SessionNotFound(session_id.to_string()))?;

        Ok(SessionSummary {
            session_id: row.0,
            workspace_root: row.1,
            model: row.2,
            created_at: parse_rfc3339(&row.3),
            updated_at: parse_rfc3339(&row.4),
            event_count: row.5 as u64,
            status: if row.6 > 0 {
                SessionStatus::AwaitingApproval
            } else {
                SessionStatus::Active
            },
        })
    }

    async fn update_session_model(
        &self,
        session_id: &str,
        model: &str,
    ) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let now = Utc::now().to_rfc3339();
        let changed = conn.execute(
            "UPDATE sessions SET model = ?1, updated_at = ?2 WHERE session_id = ?3",
            params![model, now, session_id],
        )?;
        if changed == 0 {
            return Err(StorageError::SessionNotFound(session_id.to_string()));
        }
        Ok(())
    }

    async fn list_sessions(&self, limit: usize) -> Result<Vec<SessionSummary>, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT s.session_id, s.workspace_root, s.model, s.created_at, s.updated_at,
                    (SELECT COUNT(*) FROM session_events e WHERE e.session_id = s.session_id),
                    (SELECT COUNT(*) FROM pending_approvals p WHERE p.session_id = s.session_id)
             FROM sessions s
             ORDER BY s.updated_at DESC
             LIMIT ?1",
        )?;

        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(SessionSummary {
                session_id: r.get(0)?,
                workspace_root: r.get(1)?,
                model: r.get(2)?,
                created_at: parse_rfc3339(&r.get::<_, String>(3)?),
                updated_at: parse_rfc3339(&r.get::<_, String>(4)?),
                event_count: r.get::<_, i64>(5)? as u64,
                status: if r.get::<_, i64>(6)? > 0 {
                    SessionStatus::AwaitingApproval
                } else {
                    SessionStatus::Active
                },
            })
        })?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    async fn append_event(
        &self,
        session_id: &str,
        event: SessionEvent,
    ) -> Result<EventEnvelope, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::SessionNotFound(session_id.to_string()));
        }
        Self::append_event_sync(&conn, session_id, event)
    }

    async fn load_events(&self, session_id: &str) -> Result<Vec<EventEnvelope>, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::SessionNotFound(session_id.to_string()));
        }

        let mut stmt = conn.prepare(
            "SELECT seq, event_id, timestamp, prev_hash, event_hash, payload_json
             FROM session_events
             WHERE session_id = ?1
             ORDER BY seq ASC",
        )?;

        let rows = stmt.query_map(params![session_id], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;

        let mut events = Vec::new();
        for row in rows {
            let (seq, event_id, ts_str, prev_hash, event_hash, payload_json) = row?;
            let event: SessionEvent = serde_json::from_str(&payload_json)?;
            events.push(EventEnvelope {
                seq,
                event_id,
                session_id: session_id.to_string(),
                timestamp: parse_rfc3339(&ts_str),
                prev_hash,
                event_hash,
                event,
            });
        }
        Ok(events)
    }

    async fn save_pending_approval(&self, approval: &ApprovalRequest) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let payload = serde_json::to_string(approval)?;
        conn.execute(
            "INSERT OR REPLACE INTO pending_approvals (approval_id, session_id, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                approval.approval_id,
                approval.session_id,
                payload,
                approval.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    async fn take_pending_approval(
        &self,
        session_id: &str,
        approval_id: &str,
    ) -> Result<Option<ApprovalRequest>, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let json_opt: Option<String> = conn
            .query_row(
                "SELECT payload_json FROM pending_approvals WHERE session_id = ?1 AND approval_id = ?2",
                params![session_id, approval_id],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(raw) = json_opt {
            conn.execute(
                "DELETE FROM pending_approvals WHERE approval_id = ?1",
                params![approval_id],
            )?;
            Ok(Some(serde_json::from_str(&raw)?))
        } else {
            Ok(None)
        }
    }

    async fn list_pending_approvals(
        &self,
        session_id: &str,
    ) -> Result<Vec<ApprovalRequest>, StorageError> {
        let conn = self.conn.lock().expect("sqlite mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT payload_json FROM pending_approvals WHERE session_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(serde_json::from_str(&item?)?);
        }
        Ok(out)
    }

    async fn verify_session_chain(&self, session_id: &str) -> Result<usize, StorageError> {
        let events = self.load_events(session_id).await?;
        verify_hash_chain(&events).map_err(|reason| StorageError::IntegrityViolation {
            session_id: session_id.to_string(),
            reason,
        })?;
        Ok(events.len())
    }
}

fn parse_rfc3339(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

/// Deterministically projects an append-only event stream into a valid LLM message array.
///
/// Guarantees that every `AssistantResponse` containing `tool_calls` has matching
/// `Role::Tool` replies before any subsequent `Role::User` message so interrupted
/// sessions never trigger HTTP 400 tool-call pairing errors on OpenAI / Anthropic.
pub fn reconstruct_messages(
    events: &[EventEnvelope],
    fallback_system_prompt: &str,
) -> Vec<Message> {
    let mut messages = Vec::new();
    let mut pending_tool_calls: Vec<(SessionId, String)> = Vec::new();
    let mut satisfied_ids: HashSet<String> = HashSet::new();
    let mut saw_system = false;

    for env in events {
        match &env.event {
            SessionEvent::SessionCreated { system_prompt, .. } => {
                let prompt = system_prompt.as_deref().unwrap_or(fallback_system_prompt);
                if !prompt.is_empty() {
                    messages.push(Message::system(prompt));
                    saw_system = true;
                }
            }
            SessionEvent::UserMessage { content, .. } => {
                // Flush synthetic cancellation results for any interrupted tool calls
                for (tc_id, tc_name) in pending_tool_calls.drain(..) {
                    if !satisfied_ids.contains(&tc_id) {
                        messages.push(Message::tool_result(
                            tc_id,
                            tc_name,
                            "[tool execution interrupted or superseded by new user turn]",
                        ));
                    }
                }
                satisfied_ids.clear();
                messages.push(Message::user(content.clone()));
            }
            SessionEvent::AssistantResponse {
                content,
                tool_calls,
                reasoning_items,
                ..
            } => {
                for (tc_id, tc_name) in pending_tool_calls.drain(..) {
                    if !satisfied_ids.contains(&tc_id) {
                        messages.push(Message::tool_result(
                            tc_id,
                            tc_name,
                            "[tool execution interrupted]",
                        ));
                    }
                }
                satisfied_ids.clear();
                for tc in tool_calls {
                    pending_tool_calls.push((tc.id.clone(), tc.name.clone()));
                }
                messages.push(Message::assistant_with_reasoning(
                    content.clone(),
                    tool_calls.clone(),
                    reasoning_items.clone(),
                ));
            }
            SessionEvent::ToolExecuted { result, .. } => {
                satisfied_ids.insert(result.tool_call_id.clone());
                messages.push(Message::tool_result(
                    result.tool_call_id.clone(),
                    result.name.clone(),
                    result.output.clone(),
                ));
            }
            SessionEvent::PolicyChecked { .. }
            | SessionEvent::ApprovalRequested { .. }
            | SessionEvent::ApprovalResolved { .. } => {}
        }
    }

    if !saw_system && !fallback_system_prompt.is_empty() {
        messages.insert(0, Message::system(fallback_system_prompt));
    }

    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_proto::{TokenUsage, ToolCall};

    #[tokio::test]
    async fn sqlite_store_persists_and_verifies_hash_chain() {
        let store = SqliteEventStore::in_memory().unwrap();
        store
            .create_session("sess_1", "/tmp/ws", "gpt-4.1", Some("System"))
            .await
            .unwrap();
        store
            .append_event(
                "sess_1",
                SessionEvent::UserMessage {
                    turn_id: "t1".into(),
                    content: "Hello".into(),
                    redactions_applied: 0,
                },
            )
            .await
            .unwrap();

        let verified_count = store.verify_session_chain("sess_1").await.unwrap();
        assert_eq!(verified_count, 2);
    }

    #[tokio::test]
    async fn reconstruct_messages_heals_interrupted_tool_calls() {
        let store = SqliteEventStore::in_memory().unwrap();
        store
            .create_session("sess_heal", "/tmp/ws", "gpt-4.1", Some("Sys"))
            .await
            .unwrap();
        store
            .append_event(
                "sess_heal",
                SessionEvent::UserMessage {
                    turn_id: "t1".into(),
                    content: "Run something".into(),
                    redactions_applied: 0,
                },
            )
            .await
            .unwrap();
        store
            .append_event(
                "sess_heal",
                SessionEvent::AssistantResponse {
                    turn_id: "t1".into(),
                    content: None,
                    tool_calls: vec![ToolCall {
                        id: "call_orphan".into(),
                        name: "bash".into(),
                        arguments: "{}".into(),
                        item_id: None,
                        extra: None,
                    }],
                    reasoning_items: vec![],
                    usage: TokenUsage::default(),
                },
            )
            .await
            .unwrap();
        // User sends a new message before `call_orphan` ever completed
        store
            .append_event(
                "sess_heal",
                SessionEvent::UserMessage {
                    turn_id: "t2".into(),
                    content: "Never mind, do something else".into(),
                    redactions_applied: 0,
                },
            )
            .await
            .unwrap();

        let events = store.load_events("sess_heal").await.unwrap();
        let msgs = reconstruct_messages(&events, "Sys");
        assert_eq!(msgs.len(), 5);
        assert_eq!(msgs[3].tool_call_id.as_deref(), Some("call_orphan"));
    }
}
