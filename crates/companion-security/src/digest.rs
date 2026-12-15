use companion_protocol::Action;
use sha2::{Digest, Sha256};

/// Canonical SHA-256 digest of an action. Used to bind one-time permission
/// grants and confirmations to the exact proposed action.
pub fn action_digest(action: &Action) -> String {
    let json = serde_json::to_vec(action).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(json);
    hex::encode(hasher.finalize())
}
