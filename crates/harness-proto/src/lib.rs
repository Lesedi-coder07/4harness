//! Canonical wire protocol, event-sourcing schemas, and cryptographic
//! hash-chain verification primitives.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const PROTOCOL_VERSION: &str = "v1";

pub type SessionId = String;
pub type TurnId = String;

/// Role in a normalized conversation history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Reasoning effort tier normalized across OpenAI Responses and Chat Completions APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }
}

/// Summary block inside a Responses API `reasoning` item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningSummaryPart {
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
}

/// Opaque/encrypted reasoning item preserved across stateless `/v1/responses` tool turns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningItem {
    pub id: String,
    #[serde(default)]
    pub summary: Vec<ReasoningSummaryPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_content: Option<String>,
    /// Endpoint that produced this item. It is only ever sent back to that endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// A normalized conversation message independent of any vendor LLM SDK.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_items: Vec<ReasoningItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            reasoning_items: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            reasoning_items: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    pub fn assistant(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content,
            tool_calls,
            reasoning_items: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    pub fn assistant_with_reasoning(
        content: Option<String>,
        tool_calls: Vec<ToolCall>,
        reasoning_items: Vec<ReasoningItem>,
    ) -> Self {
        Self {
            role: Role::Assistant,
            content,
            tool_calls,
            reasoning_items,
            tool_call_id: None,
            name: None,
        }
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            reasoning_items: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
        }
    }
}

/// JSON-Schema backed tool definition exposed to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing accepted arguments.
    pub parameters: serde_json::Value,
    #[serde(default)]
    pub source: ToolSource,
}

/// Starts the name of every tool from an MCP server: `mcp__<server>__<tool>`. Server names never
/// contain `__`, so the server can be read back from the name.
pub const MCP_TOOL_PREFIX: &str = "mcp__";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSource {
    #[default]
    NativeRust,
    RemoteWorker {
        worker_id: String,
    },
    Mcp {
        server: String,
    },
}

/// A model-requested tool invocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON object string (preserved verbatim for deterministic provider replay).
    pub arguments: String,
    /// Optional provider output-item identifier (e.g. OpenAI Responses `fc_...` ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// Opaque provider data that must be returned with this call (e.g. Gemini signatures).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<ProviderExtra>,
}

/// Provider data the harness stores without interpreting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderExtra {
    /// Endpoint that produced it. It is only ever sent back to that endpoint.
    pub origin: String,
    pub content: serde_json::Value,
}

impl ToolCall {
    pub fn parse_arguments(&self) -> Result<serde_json::Value, serde_json::Error> {
        if self.arguments.trim().is_empty() {
            Ok(serde_json::json!({}))
        } else {
            serde_json::from_str(&self.arguments)
        }
    }
}

/// Outcome of executing a tool inside a sandbox or remote worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub name: String,
    pub output: String,
    pub is_error: bool,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(default)]
    pub redactions_applied: usize,
}

/// Governance policy decision evaluated before any tool runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    RequireApproval { reason: String },
    Deny { reason: String },
}

/// Pending human-in-the-loop approval record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub tool_call: ToolCall,
    pub reason: String,
    pub remaining_tool_calls: Vec<ToolCall>,
    pub created_at: DateTime<Utc>,
}

/// Token & caching accounting normalized across OpenAI, Azure, Bedrock, and Anthropic.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
}

impl TokenUsage {
    pub fn accumulate(&mut self, other: &TokenUsage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.reasoning_tokens += other.reasoning_tokens;
        self.total_tokens += other.total_tokens;
    }
}

/// Real-time streaming events emitted over SSE, CLI, and broadcast channels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnStreamEvent {
    TurnStarted {
        session_id: SessionId,
        turn_id: TurnId,
        model: String,
    },
    ReasoningDelta {
        delta: String,
    },
    TextDelta {
        delta: String,
    },
    ToolCallStarted {
        index: usize,
        id: String,
        name: String,
    },
    ToolCallDelta {
        index: usize,
        arguments_delta: String,
    },
    ToolCallReady {
        tool_call: ToolCall,
    },
    PolicyEvaluated {
        tool_call_id: String,
        tool_name: String,
        decision: PolicyDecision,
    },
    ToolExecutionStarted {
        tool_call_id: String,
        tool_name: String,
    },
    ToolExecutionCompleted {
        result: ToolResult,
    },
    ApprovalRequired {
        approval: ApprovalRequest,
    },
    UsageUpdated {
        usage: TokenUsage,
    },
    TurnCompleted {
        session_id: SessionId,
        turn_id: TurnId,
        final_text: String,
        steps: usize,
        usage: TokenUsage,
    },
    /// A client stopped the turn. Sent by the daemon.
    TurnCancelled {
        session_id: SessionId,
    },
    Error {
        message: String,
    },
}

/// Immutable domain event stored in the append-only session event log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionEvent {
    SessionCreated {
        workspace_root: String,
        model: String,
        system_prompt: Option<String>,
    },
    UserMessage {
        turn_id: TurnId,
        content: String,
        redactions_applied: usize,
    },
    AssistantResponse {
        turn_id: TurnId,
        content: Option<String>,
        tool_calls: Vec<ToolCall>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reasoning_items: Vec<ReasoningItem>,
        usage: TokenUsage,
    },
    PolicyChecked {
        turn_id: TurnId,
        tool_call_id: String,
        tool_name: String,
        decision: PolicyDecision,
    },
    ToolExecuted {
        turn_id: TurnId,
        result: ToolResult,
    },
    ApprovalRequested {
        approval: ApprovalRequest,
    },
    ApprovalResolved {
        approval_id: String,
        approved: bool,
        approver: String,
        note: Option<String>,
    },
    /// Someone stopped the turn, or the only client waiting for it left.
    TurnStopped {
        stopped_by: String,
    },
}

/// Tamper-evident hash-chained event envelope persisted to SQLite / PostgreSQL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub seq: u64,
    pub event_id: String,
    pub session_id: SessionId,
    pub timestamp: DateTime<Utc>,
    pub prev_hash: String,
    pub event_hash: String,
    pub event: SessionEvent,
}

impl EventEnvelope {
    pub fn new(seq: u64, session_id: SessionId, prev_hash: String, event: SessionEvent) -> Self {
        let event_id = uuid::Uuid::new_v4().to_string();
        let timestamp = Utc::now();
        let event_hash =
            compute_event_hash(seq, &event_id, &session_id, &timestamp, &prev_hash, &event);
        Self {
            seq,
            event_id,
            session_id,
            timestamp,
            prev_hash,
            event_hash,
            event,
        }
    }

    pub fn verify_self(&self) -> bool {
        let expected = compute_event_hash(
            self.seq,
            &self.event_id,
            &self.session_id,
            &self.timestamp,
            &self.prev_hash,
            &self.event,
        );
        expected == self.event_hash
    }
}

pub fn compute_event_hash(
    seq: u64,
    event_id: &str,
    session_id: &str,
    timestamp: &DateTime<Utc>,
    prev_hash: &str,
    event: &SessionEvent,
) -> String {
    let canonical_payload =
        serde_json::to_vec(event).expect("SessionEvent is always JSON serializable");
    let mut hasher = Sha256::new();
    hasher.update(seq.to_le_bytes());
    hasher.update(b"|");
    hasher.update(event_id.as_bytes());
    hasher.update(b"|");
    hasher.update(session_id.as_bytes());
    hasher.update(b"|");
    hasher.update(timestamp.to_rfc3339().as_bytes());
    hasher.update(b"|");
    hasher.update(prev_hash.as_bytes());
    hasher.update(b"|");
    hasher.update(&canonical_payload);
    hex::encode(hasher.finalize())
}

/// Verifies an ordered slice of `EventEnvelope` items for sequence continuity
/// and cryptographic SHA-256 hash-chain integrity.
pub fn verify_hash_chain(events: &[EventEnvelope]) -> Result<(), String> {
    let mut expected_prev = GENESIS_HASH.to_string();

    for (expected_seq, env) in (1u64..).zip(events.iter()) {
        if env.seq != expected_seq {
            return Err(format!(
                "sequence discontinuity: expected seq {}, found {}",
                expected_seq, env.seq
            ));
        }
        if env.prev_hash != expected_prev {
            return Err(format!(
                "hash chain broken at seq {}: expected prev_hash {}, found {}",
                env.seq, expected_prev, env.prev_hash
            ));
        }
        if !env.verify_self() {
            return Err(format!(
                "tampered payload detected at seq {} (event_id={})",
                env.seq, env.event_id
            ));
        }
        expected_prev = env.event_hash.clone();
    }
    Ok(())
}

/// Summary metadata for listing sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: SessionId,
    pub workspace_root: String,
    pub model: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub event_count: u64,
    pub status: SessionStatus,
    /// The start of the session's first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Active,
    AwaitingApproval,
}

// ---------------------------------------------------------------------------
// Outbound Remote Worker Wire Messages (Language-Agnostic HTTP + SSE)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRegistrationRequest {
    pub worker_name: String,
    pub tools: Vec<ToolDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRegistrationResponse {
    pub worker_id: String,
    pub registered_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTaskAssignment {
    pub task_id: String,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub tool_call: ToolCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTaskCompletion {
    pub worker_id: String,
    pub output: String,
    #[serde(default)]
    pub is_error: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_chain_detects_any_payload_tampering() {
        let session_id = "sess_test_1".to_string();
        let e1 = EventEnvelope::new(
            1,
            session_id.clone(),
            GENESIS_HASH.to_string(),
            SessionEvent::SessionCreated {
                workspace_root: "/workspace".into(),
                model: "gpt-4.1".into(),
                system_prompt: None,
            },
        );
        let e2 = EventEnvelope::new(
            2,
            session_id,
            e1.event_hash.clone(),
            SessionEvent::UserMessage {
                turn_id: "turn_1".into(),
                content: "Audit this repository".into(),
                redactions_applied: 0,
            },
        );

        let chain = vec![e1, e2];
        assert!(verify_hash_chain(&chain).is_ok());

        let mut tampered = chain.clone();
        tampered[1].event = SessionEvent::UserMessage {
            turn_id: "turn_1".into(),
            content: "Modified history".into(),
            redactions_applied: 0,
        };
        let err = verify_hash_chain(&tampered).unwrap_err();
        assert!(err.contains("tampered payload detected at seq 2"));
    }
}
