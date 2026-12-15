//! The provider trait every inference backend implements.

use async_trait::async_trait;
use companion_protocol::{now_unix_ms, ProviderKind};

use crate::error::ProviderError;
use crate::types::{CapabilityReport, ChatRequest, ChatStream};

/// A provider-neutral inference backend (one configured endpoint).
///
/// Implementors must honour the cancellation token passed to
/// `chat_stream` and must apply the active NetworkPolicy before sending
/// anything.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// Stable provider instance id (matches `ProviderConfig::id`).
    fn id(&self) -> &str;

    /// Wire-format family of this provider.
    fn kind(&self) -> ProviderKind;

    /// Whether inference runs on this machine.
    fn local(&self) -> bool;

    /// List the models this provider currently offers.
    async fn list_models(&self) -> Result<Vec<companion_protocol::ModelInfo>, ProviderError>;

    /// Start a chat completion and return its event stream.
    ///
    /// HTTP-level failures (auth, not found, policy, ...) are returned as
    /// `Err` from this call; token-level progress arrives as stream items.
    /// Cancelling the token ends the stream with a final
    /// `Done { finish_reason: Cancelled }` event.
    async fn chat_stream(
        &self,
        request: ChatRequest,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<ChatStream, ProviderError>;

    /// Probe one model for reachability and capabilities.
    ///
    /// Default implementation: list models and read the capabilities of the
    /// matching entry. A listing failure (other than a policy block) is
    /// reported as an unreachable report rather than an error, because a
    /// probe is a diagnostic: "could not reach it" is a valid answer.
    async fn probe(&self, model: &str) -> Result<CapabilityReport, ProviderError> {
        let probed_at_unix_ms = now_unix_ms();
        match self.list_models().await {
            Ok(models) => {
                let found = models.iter().find(|m| {
                    m.reference.model == model
                        || m.name == model
                        || m.reference.to_string() == model
                });
                let mut evidence = vec![format!(
                    "provider '{}' listed {} model(s)",
                    self.id(),
                    models.len()
                )];
                let (streaming, tool_calling, vision) = match found {
                    Some(info) => {
                        evidence.push(format!("model '{}' present in listing", info.reference));
                        (
                            info.capabilities.streaming,
                            info.capabilities.tool_calling,
                            info.capabilities.vision,
                        )
                    }
                    None => {
                        evidence.push(format!(
                            "model '{model}' not present in listing; capabilities unverified (reported as unsupported)"
                        ));
                        (false, false, false)
                    }
                };
                Ok(CapabilityReport {
                    model: model.to_string(),
                    reachable: true,
                    streaming,
                    tool_calling,
                    vision,
                    probed: true,
                    evidence,
                    probed_at_unix_ms,
                })
            }
            Err(err) if err.is_blocked_by_policy() => Err(err),
            Err(err) => Ok(CapabilityReport {
                model: model.to_string(),
                reachable: false,
                streaming: false,
                tool_calling: false,
                vision: false,
                probed: true,
                evidence: vec![format!("listing failed: {err}")],
                probed_at_unix_ms,
            }),
        }
    }

    /// Whether the provider currently answers.
    ///
    /// Default implementation derives the answer from `list_models`.
    /// Real HTTP providers override this with a cheaper dedicated check and
    /// propagate policy blocks as errors.
    async fn health(&self) -> Result<bool, ProviderError> {
        match self.list_models().await {
            Ok(_) => Ok(true),
            Err(err) if err.is_blocked_by_policy() => Err(err),
            Err(_) => Ok(false),
        }
    }
}
