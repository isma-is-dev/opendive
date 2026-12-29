//! SQLite-backed implementation of the storage layer.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use companion_protocol::{
    new_id, new_message_id, new_session_id, now_unix_ms, ChatMessage, MessageRole, ModelRef,
    SessionDetail, SessionSummary,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::Value;

use crate::error::{Result, StorageError};
use crate::types::{ActionLogEntry, MemoryEntry, StorageStats};

/// Title stored for sessions created or renamed with an empty title.
const DEFAULT_SESSION_TITLE: &str = "New chat";
/// Upper bound applied to [`Storage::list_sessions`] limits.
const MAX_SESSION_LIST_LIMIT: u32 = 500;
/// Upper bound applied to [`Storage::list_actions`] limits.
const MAX_ACTION_LIST_LIMIT: u32 = 1000;
/// Highest schema version understood by this build.
const SCHEMA_VERSION: i64 = 1;
/// How long SQLite waits for a competing writer before failing with "busy".
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Version 1 schema. Tables are created once inside the migration transaction
/// that bumps `PRAGMA user_version` from 0 to 1.
const SCHEMA_V1: &str = r"
CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    model_provider TEXT,
    model_id TEXT,
    ephemeral INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    model_provider TEXT,
    model_id TEXT,
    task_id TEXT,
    error TEXT,
    created_at INTEGER NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE action_log (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT,
    task_id TEXT,
    generation INTEGER,
    action_summary TEXT NOT NULL,
    action_json TEXT NOT NULL,
    category TEXT NOT NULL,
    risk TEXT NOT NULL,
    decision TEXT NOT NULL,
    result_ok INTEGER NOT NULL,
    result_message TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE memories (
    id TEXT PRIMARY KEY NOT NULL,
    content TEXT NOT NULL,
    category TEXT,
    created_at INTEGER NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1
);

CREATE INDEX idx_messages_session_id ON messages(session_id);
CREATE INDEX idx_sessions_updated_at ON sessions(updated_at);
CREATE INDEX idx_action_log_created_at ON action_log(created_at);
CREATE INDEX idx_action_log_session_id ON action_log(session_id);
";

const SELECT_SESSION_BY_ID_SQL: &str = r"
SELECT s.id, s.title, s.model_provider, s.model_id, s.ephemeral,
       s.pinned, s.created_at, s.updated_at,
       (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id) AS message_count
FROM sessions s
WHERE s.id = ?1
";

const SELECT_SESSIONS_SQL: &str = r"
SELECT s.id, s.title, s.model_provider, s.model_id, s.ephemeral,
       s.pinned, s.created_at, s.updated_at,
       (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id) AS message_count
FROM sessions s
WHERE ?1 IS NULL
   OR s.title LIKE ?1 ESCAPE '\'
   OR EXISTS (
       SELECT 1 FROM messages m2
       WHERE m2.session_id = s.id AND m2.content LIKE ?1 ESCAPE '\'
   )
ORDER BY s.pinned DESC, s.updated_at DESC, s.created_at DESC, s.id DESC
LIMIT ?2
";

const SELECT_MESSAGES_SQL: &str = r"
SELECT id, role, content, model_provider, model_id, task_id, error, created_at
FROM messages
WHERE session_id = ?1
ORDER BY created_at ASC, id ASC
";

const SELECT_ACTIONS_SQL: &str = r"
SELECT id, session_id, task_id, generation, action_summary, action_json,
       category, risk, decision, result_ok, result_message, duration_ms, created_at
FROM action_log
WHERE (?1 IS NULL OR session_id = ?1)
ORDER BY created_at DESC, rowid DESC
LIMIT ?2
";

const SELECT_MEMORIES_SQL: &str = r"
SELECT id, content, category, created_at, enabled
FROM memories
ORDER BY created_at DESC, rowid DESC
";

/// SQLite-backed persistence handle for OpenDive.
///
/// `Storage` wraps a single mutex-guarded connection. It is `Send + Sync`, so
/// it can be shared across threads (typically via `Arc`) and called from async
/// runtimes through `spawn_blocking` or directly for short local queries.
///
/// Every mutating method takes the connection lock for the duration of its
/// statement(s); multi-statement operations run inside a transaction. Write
/// errors are reported through [`StorageError`] and never leave a transaction
/// half-applied.
pub struct Storage {
    conn: Mutex<Connection>,
    /// Monotonic millisecond clock used for record timestamps. Guarantees that
    /// successive records created in the same wall-clock millisecond still have
    /// strictly increasing timestamps, which keeps `ORDER BY created_at, id`
    /// deterministic and preserves insertion order.
    last_timestamp_ms: AtomicU64,
}

impl fmt::Debug for Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Storage").finish_non_exhaustive()
    }
}

impl Storage {
    /// Open (or create) a file-backed database at `path`.
    ///
    /// Missing parent directories are created. Foreign key enforcement, WAL
    /// journaling (for file databases) and a busy timeout are configured, then
    /// pending schema migrations are applied.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        configure_connection(&conn, true)?;
        migrate(&mut conn)?;
        tracing::debug!(
            path = %path.display(),
            schema_version = SCHEMA_VERSION,
            "opened companion storage"
        );
        Ok(Self::from_connection(conn))
    }

    /// Open a fresh, private in-memory database.
    ///
    /// Used by tests and by callers that explicitly want an ephemeral store.
    /// Foreign keys are enabled and the schema is migrated just like a file
    /// database.
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        migrate(&mut conn)?;
        tracing::debug!(
            schema_version = SCHEMA_VERSION,
            "opened in-memory companion storage"
        );
        Ok(Self::from_connection(conn))
    }

    fn from_connection(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
            last_timestamp_ms: AtomicU64::new(0),
        }
    }

    /// Lock the connection, recovering the guard if a previous holder panicked.
    /// SQLite rolls back uncommitted transactions on drop, so the connection
    /// remains usable after a panic in another thread.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Return a strictly increasing wall-clock timestamp in Unix milliseconds.
    fn next_timestamp(&self) -> u64 {
        let mut previous = self.last_timestamp_ms.load(Ordering::Relaxed);
        loop {
            let candidate = now_unix_ms().max(previous.saturating_add(1));
            match self.last_timestamp_ms.compare_exchange_weak(
                previous,
                candidate,
                Ordering::SeqCst,
                Ordering::Relaxed,
            ) {
                Ok(_) => return candidate,
                Err(actual) => previous = actual,
            }
        }
    }

    // ---------------------------------------------------------------------
    // Sessions
    // ---------------------------------------------------------------------

    /// Create a new chat session and return its summary.
    ///
    /// An empty (or whitespace-only) `title` is stored as `"New chat"`.
    pub fn create_session(
        &self,
        title: &str,
        model: Option<&ModelRef>,
        ephemeral: bool,
    ) -> Result<SessionSummary> {
        let id = new_session_id();
        let title = normalize_title(title);
        let now = self.next_timestamp();
        let (model_provider, model_id) = split_model(model);
        let conn = self.lock();
        conn.execute(
            "INSERT INTO sessions (id, title, model_provider, model_id, ephemeral, pinned, \
             created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                title,
                model_provider,
                model_id,
                ephemeral,
                false,
                to_i64(now),
                to_i64(now)
            ],
        )?;
        Ok(SessionSummary {
            id,
            title: title.to_string(),
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
            ephemeral,
            model: model.cloned(),
            message_count: 0,
            pinned: false,
        })
    }

    /// Validate a saved voice session without deserializing its transcript.
    pub fn session_exists(&self, id: &str) -> Result<bool> {
        Ok(self.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Fetch a session summary together with its messages ordered oldest first
    /// (`created_at, id`). Returns `Ok(None)` when the session does not exist.
    pub fn get_session(&self, id: &str) -> Result<Option<SessionDetail>> {
        let conn = self.lock();
        let summary = match fetch_session_summary(&conn, id)? {
            Some(summary) => summary,
            None => return Ok(None),
        };
        let messages = fetch_messages(&conn, id)?;
        Ok(Some(SessionDetail { summary, messages }))
    }

    /// List sessions ordered by pinned first, then most recently updated.
    ///
    /// When `query` is `Some` and not blank, only sessions whose title or one
    /// of their messages contains the query are returned. Matching uses a
    /// case-insensitive SQLite `LIKE`, with `%`, `_` and `\` escaped so that
    /// user input is treated as a literal substring. A `None` or blank query
    /// returns recent sessions.
    ///
    /// `limit` is clamped to `1..=500`.
    pub fn list_sessions(&self, query: Option<&str>, limit: u32) -> Result<Vec<SessionSummary>> {
        let limit = limit.clamp(1, MAX_SESSION_LIST_LIMIT);
        let conn = self.lock();
        fetch_sessions(&conn, query, Some(limit))
    }

    /// Change a session's title (empty titles become `"New chat"`). Renaming
    /// does not alter `updated_at`, which tracks conversation activity. Returns
    /// `false` if the session does not exist.
    pub fn rename_session(&self, id: &str, title: &str) -> Result<bool> {
        let title = normalize_title(title);
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE sessions SET title = ?1 WHERE id = ?2",
            params![title, id],
        )?;
        Ok(affected > 0)
    }

    /// Set or clear the preferred model of a session. Returns `false` if the
    /// session does not exist.
    pub fn set_session_model(&self, id: &str, model: Option<&ModelRef>) -> Result<bool> {
        let (model_provider, model_id) = split_model(model);
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE sessions SET model_provider = ?1, model_id = ?2 WHERE id = ?3",
            params![model_provider, model_id, id],
        )?;
        Ok(affected > 0)
    }

    /// Pin or unpin a session. Pinned sessions sort before unpinned ones
    /// regardless of recency; pinning does not alter `updated_at`, so unpinning
    /// restores the session's place in the recent ordering. Returns `false` if
    /// the session does not exist.
    pub fn pin_session(&self, id: &str, pinned: bool) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE sessions SET pinned = ?1 WHERE id = ?2",
            params![pinned, id],
        )?;
        Ok(affected > 0)
    }

    /// Delete a session and all of its messages (via `ON DELETE CASCADE`).
    /// Returns `false` if the session did not exist.
    pub fn delete_session(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        Ok(affected > 0)
    }

    /// Update a session's `updated_at` timestamp. Returns `false` when the
    /// session does not exist.
    fn touch_session(conn: &Connection, session_id: &str, now: u64) -> Result<bool> {
        let affected = conn.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![to_i64(now), session_id],
        )?;
        Ok(affected > 0)
    }

    // ---------------------------------------------------------------------
    // Messages
    // ---------------------------------------------------------------------

    /// Append a message to a session.
    ///
    /// The message receives a new id and timestamp, and the owning session's
    /// `updated_at` is set to the same timestamp. Returns
    /// [`StorageError::SessionNotFound`] if `session_id` does not exist.
    ///
    /// Only the fields present in the schema (role, content, model, task id,
    /// error) are persisted; attachments and tool-call metadata on
    /// `ChatMessage` are not stored and come back empty/`None` on load.
    pub fn add_message(
        &self,
        session_id: &str,
        role: MessageRole,
        content: &str,
        model: Option<&ModelRef>,
        task_id: Option<&str>,
    ) -> Result<ChatMessage> {
        let id = new_message_id();
        let now = self.next_timestamp();
        let role_label = role_to_str(role);
        let (model_provider, model_id) = split_model(model);
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [session_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StorageError::SessionNotFound(session_id.to_string()));
        }
        tx.execute(
            "INSERT INTO messages (id, session_id, role, content, model_provider, model_id, \
             task_id, error, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)",
            params![
                id,
                session_id,
                role_label,
                content,
                model_provider,
                model_id,
                task_id,
                to_i64(now)
            ],
        )?;
        Self::touch_session(&tx, session_id, now)?;
        tx.commit()?;
        Ok(ChatMessage {
            id,
            role,
            content: content.to_string(),
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            created_at_unix_ms: now,
            model: model.cloned(),
            task_id: task_id.map(str::to_owned),
            error: None,
        })
    }

    /// Replace the content of an existing message. Unknown message ids are a
    /// no-op.
    pub fn update_message_content(&self, message_id: &str, content: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = ?2",
            params![content, message_id],
        )?;
        Ok(())
    }

    /// Delete a single message. Returns `false` if it did not exist.
    pub fn delete_message(&self, message_id: &str) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM messages WHERE id = ?1", [message_id])?;
        Ok(affected > 0)
    }

    /// List messages of a session oldest first (`created_at, id`, newest last).
    /// Returns an empty vector for unknown sessions.
    pub fn list_messages(&self, session_id: &str) -> Result<Vec<ChatMessage>> {
        let conn = self.lock();
        fetch_messages(&conn, session_id)
    }

    // ---------------------------------------------------------------------
    // Settings
    // ---------------------------------------------------------------------

    /// Read a JSON setting, returning `Ok(None)` when the key is absent.
    pub fn get_setting(&self, key: &str) -> Result<Option<Value>> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        match raw {
            Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            None => Ok(None),
        }
    }

    /// Insert or replace a JSON setting.
    pub fn set_setting(&self, key: &str, value: &Value) -> Result<()> {
        let serialized = serde_json::to_string(value)?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serialized],
        )?;
        Ok(())
    }

    /// Delete a setting. Returns `false` if the key did not exist.
    pub fn delete_setting(&self, key: &str) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(affected > 0)
    }

    /// Return every setting, ordered by key.
    pub fn all_settings(&self) -> Result<BTreeMap<String, Value>> {
        let conn = self.lock();
        fetch_all_settings(&conn)
    }

    // ---------------------------------------------------------------------
    // Action audit log
    // ---------------------------------------------------------------------

    /// Append an entry to the action audit log.
    ///
    /// The caller normally supplies the entry id; if it is empty (or
    /// whitespace) a fresh `act_...` id is generated. All other fields,
    /// including `created_at_unix_ms`, are stored exactly as supplied.
    pub fn log_action(&self, entry: ActionLogEntry) -> Result<()> {
        let ActionLogEntry {
            mut id,
            session_id,
            task_id,
            generation,
            action_summary,
            action_json,
            category,
            risk,
            decision,
            result_ok,
            result_message,
            duration_ms,
            created_at_unix_ms,
        } = entry;
        if id.trim().is_empty() {
            id = new_id("act");
        }
        let conn = self.lock();
        conn.execute(
            "INSERT INTO action_log (id, session_id, task_id, generation, action_summary, \
             action_json, category, risk, decision, result_ok, result_message, duration_ms, \
             created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                session_id,
                task_id,
                generation.map(to_i64),
                action_summary,
                action_json,
                category,
                risk,
                decision,
                result_ok,
                result_message,
                to_i64(duration_ms),
                to_i64(created_at_unix_ms)
            ],
        )?;
        Ok(())
    }

    /// List action log entries newest first (`created_at` descending, then
    /// insertion order). When `session_id` is `Some`, only entries for that
    /// session are returned.
    ///
    /// `limit` is clamped to `1..=1000`.
    pub fn list_actions(
        &self,
        session_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<ActionLogEntry>> {
        let limit = limit.clamp(1, MAX_ACTION_LIST_LIMIT);
        let conn = self.lock();
        fetch_actions(&conn, session_id, Some(limit))
    }

    /// Remove every action log entry and return how many rows were deleted.
    pub fn clear_actions(&self) -> Result<u64> {
        let conn = self.lock();
        let deleted = conn.execute("DELETE FROM action_log", [])?;
        Ok(deleted as u64)
    }

    // ---------------------------------------------------------------------
    // Memories
    // ---------------------------------------------------------------------

    /// Store a new long-term memory. Memories start enabled.
    pub fn add_memory(&self, content: &str, category: Option<&str>) -> Result<MemoryEntry> {
        let id = new_id("mem");
        let now = self.next_timestamp();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO memories (id, content, category, created_at, enabled) \
             VALUES (?1, ?2, ?3, ?4, 1)",
            params![id, content, category, to_i64(now)],
        )?;
        Ok(MemoryEntry {
            id,
            content: content.to_string(),
            category: category.map(str::to_owned),
            created_at_unix_ms: now,
            enabled: true,
        })
    }

    /// List all memories, newest first.
    pub fn list_memories(&self) -> Result<Vec<MemoryEntry>> {
        let conn = self.lock();
        fetch_memories(&conn)
    }

    /// Delete a memory. Returns `false` if it did not exist.
    pub fn delete_memory(&self, id: &str) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM memories WHERE id = ?1", [id])?;
        Ok(affected > 0)
    }

    /// Enable or disable a memory. Returns `false` if it did not exist.
    pub fn set_memory_enabled(&self, id: &str, enabled: bool) -> Result<bool> {
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE memories SET enabled = ?1 WHERE id = ?2",
            params![enabled, id],
        )?;
        Ok(affected > 0)
    }

    // ---------------------------------------------------------------------
    // Export, reset and statistics
    // ---------------------------------------------------------------------

    /// Export the complete contents of the database as a JSON object:
    ///
    /// ```text
    /// {
    ///   "exportedAtUnixMs": <u64>,
    ///   "sessions": [{ "summary": <SessionSummary>, "messages": [<ChatMessage>] }],
    ///   "settings": { "<key>": <value> },
    ///   "actions": [<ActionLogEntry>],
    ///   "memories": [<MemoryEntry>]
    /// }
    /// ```
    ///
    /// All camelCase field names match the wire contracts. Sessions are
    /// ordered like [`Storage::list_sessions`] (pinned first, then most recent),
    /// each session's messages oldest first, actions newest first and memories
    /// newest first.
    pub fn export_all(&self) -> Result<Value> {
        let exported_at = self.next_timestamp();
        let conn = self.lock();
        let summaries = fetch_sessions(&conn, None, None)?;
        let mut sessions = Vec::with_capacity(summaries.len());
        for summary in summaries {
            let messages = fetch_messages(&conn, &summary.id)?;
            sessions.push(ExportSession { summary, messages });
        }
        let settings = fetch_all_settings(&conn)?;
        let actions = fetch_actions(&conn, None, None)?;
        let memories = fetch_memories(&conn)?;
        let snapshot = ExportSnapshot {
            exported_at_unix_ms: exported_at,
            sessions,
            settings,
            actions,
            memories,
        };
        Ok(serde_json::to_value(snapshot)?)
    }

    /// Delete all rows from every table (sessions, messages, settings, actions
    /// and memories) inside a single transaction. The schema is preserved.
    pub fn delete_all(&self) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute_batch(
            "DELETE FROM messages;
             DELETE FROM sessions;
             DELETE FROM settings;
             DELETE FROM action_log;
             DELETE FROM memories;",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Count rows in every table.
    pub fn stats(&self) -> Result<StorageStats> {
        let conn = self.lock();
        let stats = conn.query_row(
            "SELECT (SELECT COUNT(*) FROM sessions), \
                    (SELECT COUNT(*) FROM messages), \
                    (SELECT COUNT(*) FROM action_log), \
                    (SELECT COUNT(*) FROM memories), \
                    (SELECT COUNT(*) FROM settings)",
            [],
            |row| {
                Ok(StorageStats {
                    sessions: from_i64(row.get(0)?),
                    messages: from_i64(row.get(1)?),
                    actions: from_i64(row.get(2)?),
                    memories: from_i64(row.get(3)?),
                    settings: from_i64(row.get(4)?),
                })
            },
        )?;
        Ok(stats)
    }
}

// -------------------------------------------------------------------------
// Connection setup and migrations
// -------------------------------------------------------------------------

fn configure_connection(conn: &Connection, file_backed: bool) -> Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    if file_backed {
        let journal_mode: String =
            conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            tracing::warn!(
                journal_mode = %journal_mode,
                "SQLite did not enable WAL journal mode; continuing with reported mode"
            );
        }
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    }
    Ok(())
}

/// Bring the database schema up to [`SCHEMA_VERSION`] using `PRAGMA user_version`.
///
/// Each step runs in its own transaction together with the `user_version`
/// bump, so an interrupted migration leaves the previous version intact.
fn migrate(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    let mut version = current;
    while version < SCHEMA_VERSION {
        let tx = conn.transaction()?;
        match version {
            0 => tx.execute_batch(SCHEMA_V1)?,
            other => {
                return Err(StorageError::Migration(format!(
                    "no migration defined from schema version {other}"
                )));
            }
        }
        version += 1;
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
        tracing::debug!(
            from = version - 1,
            to = version,
            "applied companion storage migration"
        );
    }
    Ok(())
}

// -------------------------------------------------------------------------
// Query helpers
// -------------------------------------------------------------------------

fn fetch_session_summary(conn: &Connection, id: &str) -> Result<Option<SessionSummary>> {
    let summary = conn
        .query_row(SELECT_SESSION_BY_ID_SQL, [id], map_session_row)
        .optional()?;
    Ok(summary)
}

fn fetch_sessions(
    conn: &Connection,
    query: Option<&str>,
    limit: Option<u32>,
) -> Result<Vec<SessionSummary>> {
    let pattern = query
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .map(like_pattern);
    let limit_value = limit.map(i64::from).unwrap_or(-1);
    let mut stmt = conn.prepare(SELECT_SESSIONS_SQL)?;
    let rows = stmt.query_map(params![pattern, limit_value], map_session_row)?;
    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row?);
    }
    Ok(sessions)
}

fn map_session_row(row: &Row<'_>) -> rusqlite::Result<SessionSummary> {
    let model_provider: Option<String> = row.get(2)?;
    let model_id: Option<String> = row.get(3)?;
    let ephemeral: bool = row.get(4)?;
    let pinned: bool = row.get(5)?;
    let created_at: i64 = row.get(6)?;
    let updated_at: i64 = row.get(7)?;
    let message_count: i64 = row.get(8)?;
    Ok(SessionSummary {
        id: row.get(0)?,
        title: row.get(1)?,
        created_at_unix_ms: from_i64(created_at),
        updated_at_unix_ms: from_i64(updated_at),
        ephemeral,
        model: model_from_parts(model_provider, model_id),
        message_count: from_i64(message_count),
        pinned,
    })
}

struct RawMessage {
    id: String,
    role: String,
    content: String,
    model_provider: Option<String>,
    model_id: Option<String>,
    task_id: Option<String>,
    error: Option<String>,
    created_at: i64,
}

impl RawMessage {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            role: row.get(1)?,
            content: row.get(2)?,
            model_provider: row.get(3)?,
            model_id: row.get(4)?,
            task_id: row.get(5)?,
            error: row.get(6)?,
            created_at: row.get(7)?,
        })
    }

    fn into_message(self) -> Result<ChatMessage> {
        Ok(ChatMessage {
            id: self.id,
            role: role_from_str(&self.role)?,
            content: self.content,
            attachments: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            created_at_unix_ms: from_i64(self.created_at),
            model: model_from_parts(self.model_provider, self.model_id),
            task_id: self.task_id,
            error: self.error,
        })
    }
}

fn fetch_messages(conn: &Connection, session_id: &str) -> Result<Vec<ChatMessage>> {
    let mut stmt = conn.prepare(SELECT_MESSAGES_SQL)?;
    let rows = stmt.query_map([session_id], RawMessage::from_row)?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row?.into_message()?);
    }
    Ok(messages)
}

fn fetch_all_settings(conn: &Connection) -> Result<BTreeMap<String, Value>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings ORDER BY key ASC")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut settings = BTreeMap::new();
    for row in rows {
        let (key, raw) = row?;
        let value: Value = serde_json::from_str(&raw)?;
        settings.insert(key, value);
    }
    Ok(settings)
}

fn fetch_actions(
    conn: &Connection,
    session_id: Option<&str>,
    limit: Option<u32>,
) -> Result<Vec<ActionLogEntry>> {
    let limit_value = limit.map(i64::from).unwrap_or(-1);
    let mut stmt = conn.prepare(SELECT_ACTIONS_SQL)?;
    let rows = stmt.query_map(params![session_id, limit_value], map_action_row)?;
    let mut actions = Vec::new();
    for row in rows {
        actions.push(row?);
    }
    Ok(actions)
}

fn map_action_row(row: &Row<'_>) -> rusqlite::Result<ActionLogEntry> {
    let generation: Option<i64> = row.get(3)?;
    let result_ok: bool = row.get(9)?;
    let duration_ms: i64 = row.get(11)?;
    let created_at: i64 = row.get(12)?;
    Ok(ActionLogEntry {
        id: row.get(0)?,
        session_id: row.get(1)?,
        task_id: row.get(2)?,
        generation: generation.map(from_i64),
        action_summary: row.get(4)?,
        action_json: row.get(5)?,
        category: row.get(6)?,
        risk: row.get(7)?,
        decision: row.get(8)?,
        result_ok,
        result_message: row.get(10)?,
        duration_ms: from_i64(duration_ms),
        created_at_unix_ms: from_i64(created_at),
    })
}

fn fetch_memories(conn: &Connection) -> Result<Vec<MemoryEntry>> {
    let mut stmt = conn.prepare(SELECT_MEMORIES_SQL)?;
    let rows = stmt.query_map([], map_memory_row)?;
    let mut memories = Vec::new();
    for row in rows {
        memories.push(row?);
    }
    Ok(memories)
}

fn map_memory_row(row: &Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let created_at: i64 = row.get(3)?;
    Ok(MemoryEntry {
        id: row.get(0)?,
        content: row.get(1)?,
        category: row.get(2)?,
        created_at_unix_ms: from_i64(created_at),
        enabled: row.get(4)?,
    })
}

// -------------------------------------------------------------------------
// Small conversion helpers
// -------------------------------------------------------------------------

fn normalize_title(title: &str) -> &str {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        DEFAULT_SESSION_TITLE
    } else {
        trimmed
    }
}

fn split_model(model: Option<&ModelRef>) -> (Option<&str>, Option<&str>) {
    match model {
        Some(model) => (Some(model.provider.as_str()), Some(model.model.as_str())),
        None => (None, None),
    }
}

fn model_from_parts(provider: Option<String>, model: Option<String>) -> Option<ModelRef> {
    match (provider, model) {
        (Some(provider), Some(model)) if !provider.is_empty() && !model.is_empty() => {
            Some(ModelRef::new(provider, model))
        }
        _ => None,
    }
}

fn role_to_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::Tool => "tool",
    }
}

fn role_from_str(value: &str) -> Result<MessageRole> {
    match value {
        "system" => Ok(MessageRole::System),
        "user" => Ok(MessageRole::User),
        "assistant" => Ok(MessageRole::Assistant),
        "tool" => Ok(MessageRole::Tool),
        other => Err(StorageError::InvalidRole(other.to_string())),
    }
}

/// Build a `%literal%` LIKE pattern escaping `\`, `%` and `_`.
fn like_pattern(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn from_i64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

// -------------------------------------------------------------------------
// Export serialization shapes
// -------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportSnapshot {
    exported_at_unix_ms: u64,
    sessions: Vec<ExportSession>,
    settings: BTreeMap<String, Value>,
    actions: Vec<ActionLogEntry>,
    memories: Vec<MemoryEntry>,
}

#[derive(Serialize)]
struct ExportSession {
    summary: SessionSummary,
    messages: Vec<ChatMessage>,
}
