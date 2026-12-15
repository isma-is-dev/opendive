//! Local-first SQLite persistence for OpenCode Companion.
//!
//! This crate owns the durable state of the assistant: chat sessions and their
//! messages, key/value settings, the action audit log and long-term memories.
//! Everything is stored in a single SQLite database (or an in-memory database
//! for tests) accessed through a single mutex-guarded connection so that the
//! `Storage` handle is `Send + Sync` and cheap to share through an `Arc`.
//!
//! # Schema management
//!
//! The schema is versioned with SQLite's `PRAGMA user_version`. Opening a
//! database migrates it forward to the latest schema version supported by this
//! build and refuses to open databases written by newer versions.
//!
//! # Serialization
//!
//! All persisted and exported records use the same camelCase JSON field names
//! as the wire contracts in companion-protocol. Rust field names stay
//! snake_case.

mod error;
mod storage;
mod types;

pub use error::{Result, StorageError};
pub use storage::Storage;
pub use types::{ActionLogEntry, MemoryEntry, StorageStats};
