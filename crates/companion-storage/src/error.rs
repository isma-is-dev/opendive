//! Error types returned by the storage layer.

use std::io;

use thiserror::Error;

/// Convenience result alias used across companion-storage.
pub type Result<T> = std::result::Result<T, StorageError>;

/// Errors returned by [`crate::Storage`] operations.
#[derive(Debug, Error)]
pub enum StorageError {
    /// A SQLite query or constraint failed.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A JSON value could not be serialized or parsed.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// The database file or one of its parent directories could not be accessed.
    #[error("filesystem error: {0}")]
    Io(#[from] io::Error),
    /// A message was added to a session that does not exist.
    #[error("session '{0}' was not found")]
    SessionNotFound(String),
    /// A stored message row contains a role that this build does not understand.
    #[error("message row contains unknown role '{0}'")]
    InvalidRole(String),
    /// The database was written by a newer schema version than this build supports.
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchema {
        /// Schema version found in the database file.
        found: i64,
        /// Highest schema version supported by this build.
        supported: i64,
    },
    /// A schema migration could not be applied.
    #[error("schema migration error: {0}")]
    Migration(String),
}
