//! Planning, deterministic intents and guidance.
//!
//! The language model never executes anything directly: it can only request
//! structured tool calls which are parsed into typed [`companion_protocol::Action`]
//! values, evaluated by the permission engine and executed by the executor.
//! Everything observed from the desktop is wrapped as untrusted data.

pub mod agent;
pub mod annotation;
pub mod guide;
pub mod intent;
pub mod prompt;
pub mod tools;

pub use agent::{
    AgentPlanner, ConfirmationBroker, ConfirmationDecision, ObservationBundle, ObservationProvider,
    PlannerConfig, TaskRunOutcome,
};
pub use guide::{GuideEngine, GuideStepSpec, GuideTarget};
pub use intent::{is_desktop_action_request, DirectIntent, IntentRouter};
pub use tools::{parse_tool_call, tool_specs, ToolCallOutcome};
