//! Records owned by the storage layer that are not part of the wire protocol.

use serde::{Deserialize, Serialize};

/// One entry in the action audit log.
///
/// The log is append-only from the runtime's point of view: every executed or
/// rejected action is recorded with its category, risk label, decision and
/// outcome so the user can inspect what the assistant did on their computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActionLogEntry {
    /// Opaque identifier. An empty id passed to Storage::log_action is replaced
    /// with a freshly generated one.
    pub id: String,
    /// Session during which the action was proposed, when applicable.
    pub session_id: Option<String>,
    /// Task that proposed the action, when applicable.
    pub task_id: Option<String>,
    /// Task generation used for cancellation matching, when applicable.
    pub generation: Option<u64>,
    /// Short human-readable summary of the action.
    pub action_summary: String,
    /// Serialized action payload (JSON string produced by the caller).
    pub action_json: String,
    /// Semantic category of the action, e.g. open_application.
    pub category: String,
    /// Human-readable risk label, e.g. "low risk".
    pub risk: String,
    /// Policy decision, e.g. allowed, denied or confirmed.
    pub decision: String,
    /// Whether execution succeeded.
    pub result_ok: bool,
    /// Human-readable outcome or error message.
    pub result_message: String,
    /// Wall-clock duration of execution in milliseconds.
    pub duration_ms: u64,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_unix_ms: u64,
}

/// A long-term memory fragment the user has asked the assistant to remember.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    /// Opaque identifier.
    pub id: String,
    /// Memory text.
    pub content: String,
    /// Optional grouping label, e.g. preference.
    pub category: Option<String>,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_unix_ms: u64,
    /// Whether the memory is active and may be injected into prompts.
    pub enabled: bool,
}

/// Row counts for every table in the storage database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StorageStats {
    /// Number of chat sessions.
    pub sessions: u64,
    /// Number of chat messages across all sessions.
    pub messages: u64,
    /// Number of action audit log entries.
    pub actions: u64,
    /// Number of long-term memories.
    pub memories: u64,
    /// Number of key/value settings.
    pub settings: u64,
}
