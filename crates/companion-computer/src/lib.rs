//! Safe action execution.
//!
//! The executor is the only component that touches input devices, windows and
//! files. It enforces, in order:
//!
//! 1. The emergency latch is not active.
//! 2. The task generation is still current and the task is executing.
//! 3. Screen/window context still matches the observation the action was
//!    planned against (no blind clicks on stale coordinates).
//! 4. The permission engine authorizes the action (otherwise a specific
//!    confirmation request is produced for the UI).
//! 5. A timeout and cancellation token bound the execution.
//! 6. Deterministic postconditions are checked where possible.
//!
//! Planning code never executes anything directly.

pub mod executor;
pub mod testing;

pub use executor::{
    requires_fresh_context, CurrentContext, ExecuteOptions, ExecuteOutcome, ExecutionStatus,
    Executor, ExecutorError, FreshnessProvider, PlatformFreshnessProvider, ScreenText,
    ScreenTextBlock, ScreenTextReader,
};
pub use testing::{MockPlatform, MockWindow};
