//! Security core: the model is never the authority that decides whether an
//! action may run. This crate centralises:
//!
//! - [`PermissionEngine`]: policy evaluation, scoped grants and specific
//!   confirmation requests bound to an action digest.
//! - [`EmergencyStop`] and [`EmergencyMatcher`]: an LLM-independent local
//!   cancellation path for hotkeys, buttons and voice commands.
//! - [`injection`]: delimiter wrapping and heuristic detection for untrusted
//!   screen/document/web/tool content.
//! - [`redact`]: best-effort secret redaction for logs and exports.

pub mod digest;
pub mod emergency;
pub mod injection;
pub mod policy;
pub mod redact;

pub use digest::action_digest;
pub use emergency::{
    match_emergency, normalize_utterance, EmergencyMatcher, EmergencyStop,
    DEFAULT_EMERGENCY_PHRASES,
};
pub use injection::{
    has_high_severity, scan_untrusted, FindingSeverity, UntrustedContent, UntrustedSource,
};
pub use policy::{AuthContext, ConfirmationOutcome, PermissionEngine, PolicyConfig, SecurityError};
pub use redact::{redact_secrets, redact_secrets_and_env, redact_with_values};
