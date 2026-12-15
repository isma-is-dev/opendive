//! Explicit task lifecycle for computer-use tasks.
//!
//! Tasks move through a validated state machine. Every interruption or
//! cancellation bumps a generation counter and cancels a token, so late model
//! responses can never execute actions planned for an obsolete generation.

pub mod progress;
pub mod registry;
pub mod state;

pub use progress::ProgressTracker;
pub use registry::{TaskHandle, TaskRegistry};
pub use state::{StateChange, TaskError, TaskMachine};
