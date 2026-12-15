//! Observation freshness tracking.
//!
//! Only a token (frame hash, active window, capture timestamp) plus frame
//! geometry is stored; pixel data is dropped as soon as a frame is recorded.
//! The executor uses the token to reject actions that were planned against a
//! screen which has since changed.

use std::sync::{Mutex, MutexGuard};

use companion_protocol::{ObservationToken, ScreenFrame};
use serde::{Deserialize, Serialize};

use crate::diff::DiffResult;

/// Metadata of the most recent observation. Deliberately contains no pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredObservation {
    /// Freshness token handed to planners and the action executor.
    pub token: ObservationToken,
    /// Monitor the frame was captured from, when known.
    pub monitor_id: Option<u32>,
    /// Window the frame was captured from, when the capture targeted one.
    pub window_id: Option<u64>,
    /// Foreground window at capture time, when known.
    pub active_window_id: Option<u64>,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// Thread-safe single-slot store of the latest observation.
#[derive(Debug, Default)]
pub struct ObservationStore {
    inner: Mutex<Option<StoredObservation>>,
}

impl ObservationStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<StoredObservation>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Record a new observation, replacing the previous one. The frame itself
    /// is not retained: only its hash, geometry and window metadata survive.
    pub fn record(&self, frame: &ScreenFrame, active_window_id: Option<u64>, diff: &DiffResult) {
        let stored = StoredObservation {
            token: ObservationToken {
                frame_hash: diff.frame_hash.clone(),
                active_window_id,
                captured_at_unix_ms: frame.captured_at_unix_ms,
            },
            monitor_id: frame.monitor_id,
            window_id: frame.window_id,
            active_window_id,
            width: frame.width,
            height: frame.height,
        };
        *self.lock() = Some(stored);
    }

    /// Token of the latest observation, if any.
    pub fn latest(&self) -> Option<ObservationToken> {
        self.lock().as_ref().map(|stored| stored.token.clone())
    }

    /// Full metadata of the latest observation, if any.
    pub fn latest_observation(&self) -> Option<StoredObservation> {
        self.lock().clone()
    }

    /// True when `token` still describes the latest observation.
    ///
    /// The frame hash must match and, when the token carries an active window
    /// id, the stored observation must agree on it. A token without a window id
    /// is window-agnostic.
    pub fn is_fresh(&self, token: &ObservationToken) -> bool {
        let guard = self.lock();
        guard
            .as_ref()
            .map(|stored| {
                stored.token.frame_hash == token.frame_hash
                    && match token.active_window_id {
                        Some(expected) => stored.token.active_window_id == Some(expected),
                        None => true,
                    }
            })
            .unwrap_or(false)
    }

    /// Like [`Self::is_fresh`] but additionally requires the token to be at
    /// most `max_age_ms` old relative to `now_ms`. Clock skew (now before the
    /// capture timestamp) counts as age zero.
    pub fn is_fresh_with_max_age(
        &self,
        token: &ObservationToken,
        max_age_ms: u64,
        now_ms: u64,
    ) -> bool {
        self.is_fresh(token) && now_ms.saturating_sub(token.captured_at_unix_ms) <= max_age_ms
    }

    /// Forget the latest observation, e.g. after the screen was changed by an
    /// action or the capture source was lost.
    pub fn invalidate(&self) {
        *self.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{FrameDiffConfig, FrameDiffer};
    use crate::test_support;

    fn differ() -> FrameDiffer {
        FrameDiffer::new(FrameDiffConfig::default())
    }

    #[test]
    fn records_and_expires_tokens_when_the_screen_changes() {
        let store = ObservationStore::new();
        let differ = differ();
        assert!(store.latest().is_none());
        assert!(!store.is_fresh(&ObservationToken {
            frame_hash: "unknown".into(),
            active_window_id: None,
            captured_at_unix_ms: 0,
        }));

        let first = test_support::frame(64, 64);
        let first_diff = differ.diff(None, &first);
        store.record(&first, Some(7), &first_diff);
        let first_token = store.latest().expect("token");
        assert!(store.is_fresh(&first_token));
        assert_eq!(store.latest_observation().unwrap().width, 64);

        let mut second = first.clone();
        test_support::draw_block(&mut second, 0, 0, 16, 16, 200);
        let second_diff = differ.diff(Some(&first_diff.signature), &second);
        assert!(second_diff.changed);
        store.record(&second, Some(7), &second_diff);
        let second_token = store.latest().expect("token");

        assert!(
            !store.is_fresh(&first_token),
            "token for the old frame must be stale"
        );
        assert!(store.is_fresh(&second_token));
        assert_ne!(first_token.frame_hash, second_token.frame_hash);
    }

    #[test]
    fn invalidate_forgets_the_observation() {
        let store = ObservationStore::new();
        let frame = test_support::frame(32, 32);
        let diff = differ().diff(None, &frame);
        store.record(&frame, None, &diff);
        let token = store.latest().expect("token");
        assert!(store.is_fresh(&token));
        store.invalidate();
        assert!(store.latest().is_none());
        assert!(!store.is_fresh(&token));
        assert!(store.latest_observation().is_none());
    }

    #[test]
    fn window_mismatch_makes_a_token_stale() {
        let store = ObservationStore::new();
        let frame = test_support::frame(32, 32);
        let diff = differ().diff(None, &frame);
        store.record(&frame, Some(1), &diff);
        let base = store.latest().expect("token");

        let mut other_window = base.clone();
        other_window.active_window_id = Some(2);
        assert!(!store.is_fresh(&other_window));

        let mut same_window = base.clone();
        same_window.active_window_id = Some(1);
        assert!(store.is_fresh(&same_window));

        let mut agnostic = base;
        agnostic.active_window_id = None;
        assert!(store.is_fresh(&agnostic));
    }

    #[test]
    fn max_age_is_enforced() {
        let store = ObservationStore::new();
        let frame = test_support::with_captured_at(test_support::frame(32, 32), 1_000);
        let diff = differ().diff(None, &frame);
        store.record(&frame, None, &diff);
        let token = store.latest().expect("token");

        assert!(store.is_fresh_with_max_age(&token, 500, 1_500));
        assert!(store.is_fresh_with_max_age(&token, 500, 1_000));
        assert!(!store.is_fresh_with_max_age(&token, 499, 1_500));
        // Clock skew is treated as zero age.
        assert!(store.is_fresh_with_max_age(&token, 0, 900));
    }
}
