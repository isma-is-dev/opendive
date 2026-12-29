//! Bounded continuous perception loop.
//!
//! The engine polls a [`FrameSource`], diffs each capture against the last
//! signature *for the same capture target*, records the observation token and
//! publishes [`CompanionEvent::ScreenChanged`] only when the screen actually
//! changed. It adapts its interval (faster for a few frames after a change),
//! backs off on errors and never writes frames to disk or logs pixels.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use companion_events::{DropOldestQueue, EventBus};
use companion_platform::PlatformBackend;
use companion_protocol::{CaptureRequest, CompanionEvent, ObservationToken, Rect, ScreenFrame};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::diff::{FrameDiffConfig, FrameDiffer, FrameSignature};
use crate::store::ObservationStore;
use crate::PerceptionError;

/// Source of screen frames and foreground-window information.
#[async_trait]
pub trait FrameSource: Send + Sync {
    /// Capture one frame for `request`.
    async fn capture(&self, request: &CaptureRequest) -> Result<ScreenFrame, PerceptionError>;
    /// Foreground window id, when the platform exposes one.
    async fn active_window_id(&self) -> Result<Option<u64>, PerceptionError>;
}

/// [`FrameSource`] backed by any [`PlatformBackend`].
pub struct PlatformFrameSource {
    backend: Arc<dyn PlatformBackend>,
}

impl PlatformFrameSource {
    pub fn new(backend: Arc<dyn PlatformBackend>) -> Self {
        Self { backend }
    }
}

#[async_trait]
impl FrameSource for PlatformFrameSource {
    async fn capture(&self, request: &CaptureRequest) -> Result<ScreenFrame, PerceptionError> {
        self.backend
            .capture_screen(request)
            .await
            .map_err(|error| PerceptionError::Backend(error.to_string()))
    }

    async fn active_window_id(&self) -> Result<Option<u64>, PerceptionError> {
        self.backend
            .active_window()
            .await
            .map(|window| window.map(|window| window.id))
            .map_err(|error| PerceptionError::Backend(error.to_string()))
    }
}

/// Tunables for [`PerceptionEngine`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PerceptionConfig {
    /// Idle polling interval.
    pub poll_interval_ms: u64,
    /// Interval used right after a change while the screen settles.
    pub active_interval_ms: u64,
    /// Number of captures at the active interval after a change.
    pub settle_frames: u32,
    /// Frame diffing configuration.
    pub diff: FrameDiffConfig,
    /// Capture target (monitor/window/region).
    pub capture_request: CaptureRequest,
    /// Capacity of the bounded pending-snapshot queue.
    pub max_pending_events: usize,
}

impl Default for PerceptionConfig {
    fn default() -> Self {
        Self {
            poll_interval_ms: 350,
            active_interval_ms: 120,
            settle_frames: 2,
            diff: FrameDiffConfig::default(),
            capture_request: CaptureRequest::default(),
            max_pending_events: 64,
        }
    }
}

/// One perception result. Contains no pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionSnapshot {
    /// Freshness token of this observation.
    pub token: ObservationToken,
    /// Whether the frame differed significantly from the previous one.
    pub changed: bool,
    /// Changed-tile ratio, `0.0..=1.0`.
    pub changed_ratio: f32,
    /// Screen-space regions covering changed tiles.
    pub regions: Vec<Rect>,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Capture timestamp in Unix milliseconds.
    pub captured_at_unix_ms: u64,
    /// Foreground window at capture time, when known.
    pub active_window_id: Option<u64>,
}

/// Counters for one engine instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionMetrics {
    /// Successful captures.
    pub captures: u64,
    /// Captures reported as changed.
    pub changes: u64,
    /// Failed captures / backend errors.
    pub errors: u64,
    /// Snapshots evicted from the bounded pending queue.
    pub dropped_events: u64,
}

#[derive(Debug, Default)]
struct EngineState {
    last_signature: Option<FrameSignature>,
    last_target: Option<(Option<u32>, Option<u64>)>,
    latest: Option<PerceptionSnapshot>,
    last_monitor_id: Option<u32>,
    metrics: PerceptionMetrics,
}

/// Arc-friendly perception engine. [`Self::observe_now`] is safe to call from
/// several tasks; [`Self::run`] serialises captures in one loop so overlapping
/// captures are impossible by construction.
pub struct PerceptionEngine {
    config: PerceptionConfig,
    source: Arc<dyn FrameSource>,
    differ: FrameDiffer,
    store: ObservationStore,
    state: Mutex<EngineState>,
}

impl std::fmt::Debug for PerceptionEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PerceptionEngine")
            .field("config", &self.config)
            .field("metrics", &self.metrics())
            .finish_non_exhaustive()
    }
}

impl PerceptionEngine {
    pub fn new(config: PerceptionConfig, source: Arc<dyn FrameSource>) -> Self {
        let differ = FrameDiffer::new(config.diff.clone());
        Self {
            config,
            source,
            differ,
            store: ObservationStore::new(),
            state: Mutex::new(EngineState::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, EngineState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn config(&self) -> &PerceptionConfig {
        &self.config
    }

    /// Capture one frame, diff it against the last signature for the same
    /// target, update the store and metrics, and return the snapshot.
    ///
    /// No events are emitted here; use [`Self::run`] for the event loop.
    pub async fn observe_now(&self) -> Result<PerceptionSnapshot, PerceptionError> {
        self.observe_with_frame(None)
            .await
            .map(|(snapshot, _)| snapshot)
    }

    /// Return the exact source frame alongside the tile-diff snapshot.
    /// The perception store still retains only metadata and signatures.
    pub async fn observe_with_frame(
        &self,
        foreground_monitor: Option<u32>,
    ) -> Result<(PerceptionSnapshot, ScreenFrame), PerceptionError> {
        let mut request = self.config.capture_request.clone();
        if request == CaptureRequest::default() {
            request.monitor = foreground_monitor;
        }
        let frame = match self.source.capture(&request).await {
            Ok(frame) => frame,
            Err(error) => {
                self.lock().metrics.errors += 1;
                return Err(error);
            }
        };
        let active_window_id = match self.source.active_window_id().await {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(error = %error, "active window lookup failed; continuing without it");
                None
            }
        };

        let mut state = self.lock();
        state.metrics.captures += 1;
        let target = (frame.monitor_id, frame.window_id);
        let previous = if state.last_target == Some(target) {
            state.last_signature.as_ref()
        } else {
            None
        };
        let diff = self.differ.diff(previous, &frame);
        self.store.record(&frame, active_window_id, &diff);
        let token = self.store.latest().expect("record always stores a token");
        if diff.changed {
            state.metrics.changes += 1;
        }
        state.last_signature = Some(diff.signature.clone());
        state.last_target = Some(target);
        state.last_monitor_id = frame.monitor_id;
        let snapshot = PerceptionSnapshot {
            token,
            changed: diff.changed,
            changed_ratio: diff.changed_ratio,
            regions: diff.regions.clone(),
            width: frame.width,
            height: frame.height,
            captured_at_unix_ms: frame.captured_at_unix_ms,
            active_window_id,
        };
        state.latest = Some(snapshot.clone());
        Ok((snapshot, frame))
    }

    /// The observation freshness store updated by this engine.
    pub fn store(&self) -> &ObservationStore {
        &self.store
    }

    /// Most recent snapshot, if any.
    pub fn latest(&self) -> Option<PerceptionSnapshot> {
        self.lock().latest.clone()
    }

    /// Copy of the current counters.
    pub fn metrics(&self) -> PerceptionMetrics {
        self.lock().metrics
    }

    /// Run the continuous loop until `cancel` fires.
    ///
    /// Captures are strictly sequential, so they can never overlap. After a
    /// change the next `settle_frames` captures use `active_interval_ms`;
    /// otherwise `poll_interval_ms` applies. Errors back off exponentially up
    /// to two seconds. Pending snapshots go through a bounded
    /// [`DropOldestQueue`] so a slow consumer can never grow memory.
    pub async fn run(self: Arc<Self>, cancel: CancellationToken, bus: EventBus) {
        let pending = DropOldestQueue::new(self.config.max_pending_events.max(1));
        let mut settle_remaining: u32 = 0;
        let mut backoff_ms: u64 = 0;
        // Assigned in both match arms before it is read by the sleep below.
        let mut interval_ms;
        loop {
            if cancel.is_cancelled() {
                break;
            }
            match self.observe_now().await {
                Ok(snapshot) => {
                    backoff_ms = 0;
                    if snapshot.changed {
                        settle_remaining = self.config.settle_frames;
                        let dropped = pending.push(snapshot);
                        if dropped {
                            self.lock().metrics.dropped_events += 1;
                        }
                        let monitor_id = self.lock().last_monitor_id;
                        // Coalesce: only the freshest pending snapshot leaves.
                        while let Some(latest) = pending.pop_latest() {
                            let _ = bus.publish(CompanionEvent::ScreenChanged {
                                monitor_id,
                                changed_ratio: latest.changed_ratio,
                                regions: latest.regions.len(),
                            });
                        }
                    } else {
                        settle_remaining = settle_remaining.saturating_sub(1);
                    }
                    interval_ms = if settle_remaining > 0 {
                        self.config.active_interval_ms.max(1)
                    } else {
                        self.config.poll_interval_ms.max(1)
                    };
                }
                Err(error) => {
                    tracing::warn!(error = %error, "perception capture failed; backing off");
                    backoff_ms = if backoff_ms == 0 {
                        self.config.poll_interval_ms.max(10)
                    } else {
                        backoff_ms.saturating_mul(2).min(2_000)
                    };
                    interval_ms = backoff_ms;
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(interval_ms)) => {}
            }
        }
        tracing::debug!("perception loop stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::test_support;

    struct MockFrameSource {
        frames: Mutex<VecDeque<Result<ScreenFrame, String>>>,
        active_window: Mutex<Option<u64>>,
    }

    impl MockFrameSource {
        fn new(frames: Vec<Result<ScreenFrame, String>>) -> Self {
            Self {
                frames: Mutex::new(frames.into()),
                active_window: Mutex::new(None),
            }
        }

        fn with_active_window(self, id: u64) -> Self {
            *self.active_window.lock().unwrap() = Some(id);
            self
        }
    }

    #[async_trait]
    impl FrameSource for MockFrameSource {
        async fn capture(&self, _request: &CaptureRequest) -> Result<ScreenFrame, PerceptionError> {
            self.frames
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err("no more frames".to_string()))
                .map_err(PerceptionError::Backend)
        }

        async fn active_window_id(&self) -> Result<Option<u64>, PerceptionError> {
            Ok(*self.active_window.lock().unwrap())
        }
    }

    fn changed_frames() -> (ScreenFrame, ScreenFrame) {
        let first = test_support::frame(128, 96);
        let mut second = first.clone();
        test_support::draw_block(&mut second, 40, 30, 40, 40, 200);
        (first, second)
    }

    #[tokio::test]
    async fn observe_now_tracks_changes_freshness_and_metrics() {
        let (first, second) = changed_frames();
        let source = Arc::new(
            MockFrameSource::new(vec![Ok(first.clone()), Ok(first), Ok(second)])
                .with_active_window(7),
        );
        let engine = PerceptionEngine::new(PerceptionConfig::default(), source);

        let obs1 = engine.observe_now().await.expect("capture");
        assert!(!obs1.changed, "first frame is a baseline");
        assert!(engine.store().is_fresh(&obs1.token));

        let obs2 = engine.observe_now().await.expect("capture");
        assert!(!obs2.changed, "identical frame");
        assert!(engine.store().is_fresh(&obs2.token));

        let obs3 = engine.observe_now().await.expect("capture");
        assert!(obs3.changed);
        assert!(!obs3.regions.is_empty());
        assert!(!engine.store().is_fresh(&obs1.token), "old token is stale");
        assert!(engine.store().is_fresh(&obs3.token));
        assert_eq!(obs3.active_window_id, Some(7));

        let metrics = engine.metrics();
        assert_eq!(metrics.captures, 3);
        assert_eq!(metrics.changes, 1);
        assert_eq!(metrics.errors, 0);
        assert_eq!(engine.latest().expect("latest").token, obs3.token);
    }

    #[tokio::test]
    async fn errors_are_counted_and_recovery_works() {
        let frame = test_support::frame(64, 64);
        let source = Arc::new(MockFrameSource::new(vec![
            Err("boom".to_string()),
            Ok(frame),
        ]));
        let engine = PerceptionEngine::new(PerceptionConfig::default(), source);

        assert!(engine.observe_now().await.is_err());
        assert_eq!(engine.metrics().errors, 1);
        assert_eq!(engine.metrics().captures, 0);

        assert!(engine.observe_now().await.is_ok());
        assert_eq!(engine.metrics().captures, 1);
        assert_eq!(engine.metrics().errors, 1);
    }

    #[tokio::test]
    async fn run_loop_emits_only_changes_and_stops_on_cancel() {
        let (first, second) = changed_frames();
        let source = Arc::new(MockFrameSource::new(vec![
            Ok(first.clone()),
            Ok(first),
            Ok(second.clone()),
            Ok(second.clone()),
            Ok(second),
        ]));
        let config = PerceptionConfig {
            poll_interval_ms: 10,
            active_interval_ms: 10,
            settle_frames: 1,
            ..PerceptionConfig::default()
        };
        let engine = Arc::new(PerceptionEngine::new(config, source));
        let bus = EventBus::new(64);
        let mut rx = bus.subscribe();
        let cancel = CancellationToken::new();
        let handle = tokio::spawn(engine.clone().run(cancel.clone(), bus));

        let envelope = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("event within deadline")
            .expect("event");
        match envelope.event {
            CompanionEvent::ScreenChanged {
                changed_ratio,
                regions,
                ..
            } => {
                assert!(changed_ratio > 0.0);
                assert!(regions > 0);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(rx.try_recv().is_err(), "only one change event expected");

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("loop exits after cancel")
            .expect("task");
        assert_eq!(engine.metrics().changes, 1);
    }
}
