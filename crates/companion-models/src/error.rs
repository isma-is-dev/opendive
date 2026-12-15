//! Error types for the model layer.

use thiserror::Error;

/// Errors a model provider can return.
///
/// Messages must never contain API keys, request headers or image payloads;
/// HTTP error bodies are truncated before they reach these variants.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProviderError {
    /// A non-success HTTP status that has no more specific variant.
    #[error("http error: {0}")]
    Http(String),
    /// The provider rejected the credentials (HTTP 401 or 403).
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    /// The provider reported that the resource or model does not exist (HTTP 404).
    #[error("not found: {0}")]
    NotFound(String),
    /// The provider answered, but the payload could not be understood.
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    /// The request never produced a usable HTTP response (DNS, connect, timeout, reset).
    #[error("network error: {0}")]
    Network(String),
    /// The active NetworkPolicy forbids talking to this URL at all.
    #[error("blocked by network policy: {0}")]
    BlockedByPolicy(String),
    /// The caller cancelled the operation through its cancellation token.
    #[error("cancelled")]
    Cancelled,
    /// The provider does not support the requested operation.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The provider configuration is broken (no base URL, missing API key, ...).
    #[error("invalid provider configuration: {0}")]
    Config(String),
}

impl ProviderError {
    /// Whether this error represents a caller cancellation.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// Whether this error was produced by the network policy gate.
    pub fn is_blocked_by_policy(&self) -> bool {
        matches!(self, Self::BlockedByPolicy(_))
    }
}
