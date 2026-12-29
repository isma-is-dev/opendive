//! Audio playback.
//!
//! [`Playback`] plays an [`AudioClip`] to completion or until its
//! cancellation token fires (barge-in), reporting which happened through
//! [`PlaybackOutcome`]. [`RodioPlayback`] is the real device-backed engine;
//! it runs on a blocking thread because `rodio`'s output stream is not
//! meant to be driven from async tasks. [`MockPlayback`] simulates playback
//! for tests and never touches a device.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::tts::AudioClip;
use crate::VoiceError;

/// How a playback attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackOutcome {
    Finished,
    Interrupted,
}

/// One clip played (or attempted) by [`MockPlayback`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayedClip {
    pub samples: usize,
    pub sample_rate: u32,
    pub duration_ms: u64,
    pub interrupted: bool,
}

/// Plays audio clips, honouring cancellation.
#[async_trait]
pub trait Playback: Send + Sync {
    async fn play(
        &self,
        clip: AudioClip,
        cancel: CancellationToken,
    ) -> Result<PlaybackOutcome, VoiceError>;
}

/// Simulate playback without touching audio hardware.
///
/// With [`MockPlayback::new`] the simulated wait equals the clip's own
/// duration; [`MockPlayback::with_duration`] fixes the wait regardless of
/// clip length (handy for interrupt tests). Cancellation always wins.
#[derive(Debug, Clone)]
pub struct MockPlayback {
    simulated: Option<Duration>,
    played: Arc<Mutex<Vec<PlayedClip>>>,
}

impl Default for MockPlayback {
    fn default() -> Self {
        Self::new()
    }
}

impl MockPlayback {
    pub fn new() -> Self {
        Self {
            simulated: None,
            played: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn with_duration(simulated: Duration) -> Self {
        Self {
            simulated: Some(simulated),
            played: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn played(&self) -> Vec<PlayedClip> {
        self.played.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn play_count(&self) -> usize {
        self.played.lock().map(|g| g.len()).unwrap_or_default()
    }
}

#[async_trait]
impl Playback for MockPlayback {
    async fn play(
        &self,
        clip: AudioClip,
        cancel: CancellationToken,
    ) -> Result<PlaybackOutcome, VoiceError> {
        let wait = self
            .simulated
            .unwrap_or_else(|| Duration::from_millis(clip.duration_ms()));
        let record = PlayedClip {
            samples: clip.pcm.len(),
            sample_rate: clip.sample_rate,
            duration_ms: clip.duration_ms(),
            interrupted: false,
        };
        // Cancellation is checked first (biased select) so a token that is
        // already cancelled interrupts even a zero-length simulation.
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => PlaybackOutcome::Interrupted,
            _ = tokio::time::sleep(wait) => PlaybackOutcome::Finished,
        };
        let mut finished = record;
        finished.interrupted = outcome == PlaybackOutcome::Interrupted;
        if let Ok(mut g) = self.played.lock() {
            g.push(finished);
        }
        Ok(outcome)
    }
}

/// Real playback through `rodio`.
///
/// Opening the output device can fail on machines without audio hardware;
/// that surfaces as [`VoiceError::Audio`] ("no output device: …") instead
/// of a panic. An empty clip finishes immediately without opening a device.
#[derive(Debug, Clone, Copy, Default)]
pub struct RodioPlayback;

impl RodioPlayback {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Playback for RodioPlayback {
    async fn play(
        &self,
        clip: AudioClip,
        cancel: CancellationToken,
    ) -> Result<PlaybackOutcome, VoiceError> {
        if clip.pcm.is_empty() {
            return Ok(PlaybackOutcome::Finished);
        }
        let sample_rate = rodio::SampleRate::new(clip.sample_rate).ok_or_else(|| {
            VoiceError::InvalidInput("clip sample rate must be greater than zero".to_string())
        })?;
        let outcome =
            tokio::task::spawn_blocking(move || -> Result<PlaybackOutcome, VoiceError> {
                let stream = rodio::DeviceSinkBuilder::open_default_sink()
                    .map_err(|e| VoiceError::Audio(format!("no output device: {e}")))?;
                let sink = rodio::Player::connect_new(stream.mixer());
                let source = rodio::buffer::SamplesBuffer::new(
                    rodio::ChannelCount::MIN,
                    sample_rate,
                    clip.pcm,
                );
                sink.append(source);
                loop {
                    if cancel.is_cancelled() {
                        debug!("playback interrupted by cancellation");
                        sink.stop();
                        return Ok(PlaybackOutcome::Interrupted);
                    }
                    if sink.empty() {
                        return Ok(PlaybackOutcome::Finished);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
            .await
            .map_err(|e| VoiceError::Audio(format!("playback task failed: {e}")))?;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tts::AudioClip;
    use std::time::Instant;

    fn clip(duration_ms: u64) -> AudioClip {
        AudioClip {
            pcm: vec![0.1; (16000 * duration_ms / 1000) as usize],
            sample_rate: 16000,
        }
    }

    #[tokio::test]
    async fn mock_playback_finishes_and_records() {
        let playback = MockPlayback::with_duration(Duration::from_millis(10));
        let outcome = playback
            .play(clip(500), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(outcome, PlaybackOutcome::Finished);
        let played = playback.played();
        assert_eq!(played.len(), 1);
        assert_eq!(played[0].duration_ms, 500);
        assert!(!played[0].interrupted);
    }

    #[tokio::test]
    async fn mock_playback_default_duration_follows_clip() {
        let playback = MockPlayback::new();
        let start = Instant::now();
        let outcome = playback
            .play(clip(60), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(outcome, PlaybackOutcome::Finished);
        assert!(start.elapsed() >= Duration::from_millis(50));
    }

    #[tokio::test]
    async fn mock_playback_pre_cancelled_token_interrupts() {
        let playback = MockPlayback::with_duration(Duration::from_secs(30));
        let token = CancellationToken::new();
        token.cancel();
        let outcome = playback.play(clip(1000), token).await.unwrap();
        assert_eq!(outcome, PlaybackOutcome::Interrupted);
        assert!(playback.played()[0].interrupted);
    }

    #[tokio::test]
    async fn mock_playback_mid_play_cancellation_interrupts_promptly() {
        let playback = MockPlayback::with_duration(Duration::from_secs(30));
        let token = CancellationToken::new();
        let canceller = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            canceller.cancel();
        });
        let start = Instant::now();
        let outcome = playback.play(clip(1000), token).await.unwrap();
        assert_eq!(outcome, PlaybackOutcome::Interrupted);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "cancellation took too long: {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn rodio_empty_clip_finishes_without_a_device() {
        // Guarded fast path: no device is opened for an empty clip, so this
        // is safe on machines without audio hardware.
        let playback = RodioPlayback::new();
        let empty = AudioClip {
            pcm: Vec::new(),
            sample_rate: 16000,
        };
        assert_eq!(
            playback
                .play(empty, CancellationToken::new())
                .await
                .unwrap(),
            PlaybackOutcome::Finished
        );
        let bad_rate = AudioClip {
            pcm: vec![0.0; 10],
            sample_rate: 0,
        };
        assert!(matches!(
            playback.play(bad_rate, CancellationToken::new()).await,
            Err(VoiceError::InvalidInput(_))
        ));
    }
}
