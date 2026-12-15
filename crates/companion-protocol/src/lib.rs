//! Versioned data contracts shared by every OpenDive subsystem.
//!
//! Everything that crosses a subsystem, IPC or persistence boundary is defined
//! here so that UI, runtime, planner, executor and platform adapters agree on
//! one wire format. Field names are camelCase on the wire.

pub mod action;
pub mod annotation;
pub mod chat;
pub mod event;
pub mod guide;
pub mod ids;
pub mod model;
pub mod permission;
pub mod platform;
pub mod task;
pub mod voice;

pub use action::*;
pub use annotation::*;
pub use chat::*;
pub use event::*;
pub use guide::*;
pub use ids::*;
pub use model::*;
pub use permission::*;
pub use platform::*;
pub use task::*;
pub use voice::*;

/// Protocol version of the contracts in this crate.
pub const PROTOCOL_VERSION: &str = "0.1.0";
