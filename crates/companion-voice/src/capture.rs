//! Microphone capture with `cpal`.
//!
//! [`start_capture`] runs the `cpal` stream on a dedicated thread (the
//! stream type is not `Send` on every platform) and forwards mono 16 kHz
//! frames into a bounded Tokio channel. When the consumer falls behind,
//! frames are dropped rather than blocking the audio callback, and the
//! drop count is kept on the [`CaptureHandle`].
//!
//! Hardware is only touched by [`start_capture`] / [`list_input_devices`];
//! the mixing/resampling/channel helpers are pure and unit-tested.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::pcm::{mix_to_mono, resample_linear};
use crate::{AudioDeviceInfo, VoiceError};

/// Which microphone to open and what rate to deliver.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    /// Exact device name as reported by [`list_input_devices`]; `None`
    /// selects the platform default input.
    pub device_name: Option<String>,
    pub target_sample_rate: u32,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            device_name: None,
            target_sample_rate: 16000,
        }
    }
}

/// Handle to a running capture. Dropping it (or calling
/// [`CaptureHandle::stop`]) cancels the capture thread.
pub struct CaptureHandle {
    pub sample_rate: u32,
    dropped: Arc<AtomicU64>,
    cancel: CancellationToken,
    join: Option<std::thread::JoinHandle<()>>,
}

impl CaptureHandle {
    /// Frames dropped because the receiving channel was full (or closed).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Cancel capture and wait for the capture thread to release the
    /// device.
    pub fn stop(mut self) {
        self.cancel.cancel();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl std::fmt::Debug for CaptureHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureHandle")
            .field("sample_rate", &self.sample_rate)
            .field("dropped_frames", &self.dropped_frames())
            .field("cancelled", &self.cancel.is_cancelled())
            .finish()
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Enumerate input devices: names from the platform host, deduplicated,
/// with the default device flagged. Returns an empty list when the host
/// reports no inputs. A successful list is not proof of recording or of
/// microphone permissions. CPAL can omit devices it cannot enumerate.
pub fn list_input_devices() -> Result<Vec<AudioDeviceInfo>, VoiceError> {
    #[cfg(target_os = "linux")]
    validate_alsa_config()?;
    let host = cpal::default_host();
    let default_name = host.default_input_device().and_then(|d| d.name().ok());
    let devices = host
        .input_devices()
        .map_err(|e| VoiceError::Audio(format!("listing input devices failed: {e}")))?;
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for device in devices {
        let name = device
            .name()
            .unwrap_or_else(|_| "unknown microphone".to_string());
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        out.push(AudioDeviceInfo {
            id: name.clone(),
            is_default: default_name.as_deref() == Some(name.as_str()),
            name,
            kind: "microphone".to_string(),
        });
    }
    Ok(out)
}

#[cfg(target_os = "linux")]
fn validate_alsa_config() -> Result<(), VoiceError> {
    // A missing file can be skipped by ALSA without returning an error.
    // Check an explicit single absolute path. Leave lists, relative paths
    // and ALSA's own path expansion to the backend.
    if let Some(path) = std::env::var_os("ALSA_CONFIG_PATH") {
        let single_path = !path
            .as_encoded_bytes()
            .iter()
            .any(|b| matches!(b, b' ' | b':'));
        let path = std::path::Path::new(&path);
        if single_path && path.is_absolute() && !path.is_file() {
            return Err(VoiceError::Audio(
                "ALSA configuration file is unavailable".into(),
            ));
        }
    }

    // ALSA/CPAL may also return zero hints after a configuration parse error.
    // This configuration check neither builds nor starts an audio stream.
    // SAFETY: snd_config_update takes no pointers and locks the shared
    // configuration internally. This code retains no ALSA handles.
    let result = unsafe { alsa_sys::snd_config_update() };
    if result < 0 {
        return Err(VoiceError::Audio(
            "could not load ALSA configuration".into(),
        ));
    }
    Ok(())
}

/// Send one frame without blocking; count and report drops.
pub(crate) fn try_send_frame(
    frames: &mpsc::Sender<Vec<f32>>,
    frame: Vec<f32>,
    dropped: &AtomicU64,
) -> bool {
    match frames.try_send(frame) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}

/// Downmix interleaved samples to mono, resample to the target rate and
/// forward the frame (dropping it when the channel is full). Pure apart
/// from the channel send, hence unit-testable without hardware.
pub(crate) fn process_interleaved(
    samples: &[f32],
    channels: u16,
    input_rate: u32,
    target_rate: u32,
    frames: &mpsc::Sender<Vec<f32>>,
    dropped: &AtomicU64,
) -> bool {
    let mono = mix_to_mono(samples, channels);
    let frame = if input_rate == target_rate || target_rate == 0 {
        mono
    } else {
        resample_linear(&mono, input_rate, target_rate)
    };
    try_send_frame(frames, frame, dropped)
}

type ReadyResult = Result<(u32, std::sync::Arc<AtomicU64>), String>;

/// Start capturing from the microphone. Blocks briefly until the stream is
/// ready (or fails), so configuration errors such as "no input device"
/// come back synchronously as [`VoiceError::Audio`]. Frames arrive on
/// `frames` as mono samples at `config.target_sample_rate`.
pub fn start_capture(
    config: CaptureConfig,
    frames: mpsc::Sender<Vec<f32>>,
    cancel: CancellationToken,
) -> Result<CaptureHandle, VoiceError> {
    if config.target_sample_rate == 0 {
        return Err(VoiceError::InvalidInput(
            "target sample rate must be greater than zero".to_string(),
        ));
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<ReadyResult>(1);
    let thread_cancel = cancel.clone();
    let device_name = config.device_name.clone();
    let target_rate = config.target_sample_rate;
    let join = std::thread::Builder::new()
        .name("companion-voice-capture".to_string())
        .spawn(move || {
            run_capture_thread(device_name, target_rate, frames, thread_cancel, ready_tx);
        })
        .map_err(|e| VoiceError::Audio(format!("spawning capture thread failed: {e}")))?;
    match ready_rx.recv() {
        Ok(Ok((sample_rate, dropped))) => Ok(CaptureHandle {
            sample_rate,
            dropped,
            cancel,
            join: Some(join),
        }),
        Ok(Err(message)) => {
            let _ = join.join();
            Err(VoiceError::Audio(message))
        }
        Err(_) => {
            let _ = join.join();
            Err(VoiceError::Audio(
                "microphone capture thread exited before the stream was ready".to_string(),
            ))
        }
    }
}

fn run_capture_thread(
    device_name: Option<String>,
    target_rate: u32,
    frames: mpsc::Sender<Vec<f32>>,
    cancel: CancellationToken,
    ready: std::sync::mpsc::SyncSender<ReadyResult>,
) {
    let dropped = Arc::new(AtomicU64::new(0));
    let stream = match build_stream(device_name, target_rate, &frames, &dropped) {
        Ok((stream, rate)) => {
            if ready.send(Ok((rate, dropped.clone()))).is_err() {
                return;
            }
            stream
        }
        Err(message) => {
            let _ = ready.send(Err(message));
            return;
        }
    };
    if let Err(e) = stream.play() {
        warn!("microphone stream play failed: {e}");
        return;
    }
    debug!("microphone capture running");
    while !cancel.is_cancelled() {
        std::thread::sleep(Duration::from_millis(10));
    }
    debug!("microphone capture stopped");
    // `stream` is dropped here, releasing the device.
}

fn build_stream(
    device_name: Option<String>,
    target_rate: u32,
    frames: &mpsc::Sender<Vec<f32>>,
    dropped: &Arc<AtomicU64>,
) -> Result<(cpal::Stream, u32), String> {
    let host = cpal::default_host();
    let device = match &device_name {
        Some(wanted) => {
            let mut found = None;
            match host.input_devices() {
                Ok(devices) => {
                    for candidate in devices {
                        if candidate.name().ok().as_deref() == Some(wanted.as_str()) {
                            found = Some(candidate);
                            break;
                        }
                    }
                }
                Err(e) => return Err(format!("listing input devices failed: {e}")),
            }
            found.ok_or_else(|| format!("input device not found: {wanted}"))?
        }
        None => host
            .default_input_device()
            .ok_or_else(|| "no default input device available".to_string())?,
    };
    let supported = device
        .default_input_config()
        .map_err(|e| format!("no supported input configuration: {e}"))?;
    let stream_config = supported.config();
    let channels = stream_config.channels;
    let input_rate = stream_config.sample_rate.0;
    let format = supported.sample_format();

    let frames_f32 = frames.clone();
    let dropped_f32 = dropped.clone();
    let err_fn = |err: cpal::StreamError| {
        warn!("microphone stream error: {err}");
    };
    let stream = match format {
        cpal::SampleFormat::F32 => {
            let frames = frames_f32.clone();
            let dropped = dropped_f32.clone();
            device
                .build_input_stream(
                    &stream_config,
                    move |data: &[f32], _info| {
                        process_interleaved(
                            data,
                            channels,
                            input_rate,
                            target_rate,
                            &frames,
                            &dropped,
                        );
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("building input stream failed: {e}"))?
        }
        cpal::SampleFormat::I16 => {
            let frames = frames_f32.clone();
            let dropped = dropped_f32.clone();
            device
                .build_input_stream(
                    &stream_config,
                    move |data: &[i16], _info| {
                        let samples: Vec<f32> =
                            data.iter().map(|s| *s as f32 / i16::MAX as f32).collect();
                        process_interleaved(
                            &samples,
                            channels,
                            input_rate,
                            target_rate,
                            &frames,
                            &dropped,
                        );
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("building input stream failed: {e}"))?
        }
        cpal::SampleFormat::U16 => {
            let frames = frames_f32.clone();
            let dropped = dropped_f32.clone();
            device
                .build_input_stream(
                    &stream_config,
                    move |data: &[u16], _info| {
                        let samples: Vec<f32> = data
                            .iter()
                            .map(|s| (*s as f32 - u16::MAX as f32 / 2.0) / (u16::MAX as f32 / 2.0))
                            .collect();
                        process_interleaved(
                            &samples,
                            channels,
                            input_rate,
                            target_rate,
                            &frames,
                            &dropped,
                        );
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("building input stream failed: {e}"))?
        }
        _ => return Err(format!("unsupported input sample format: {format:?}")),
    };
    Ok((stream, target_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_send_frame_counts_drops_when_full() {
        let (tx, mut rx) = mpsc::channel::<Vec<f32>>(1);
        let dropped = AtomicU64::new(0);
        assert!(try_send_frame(&tx, vec![1.0], &dropped));
        assert!(!try_send_frame(&tx, vec![2.0], &dropped));
        assert!(!try_send_frame(&tx, vec![3.0], &dropped));
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
        assert_eq!(rx.blocking_recv().unwrap(), vec![1.0]);
        assert!(try_send_frame(&tx, vec![4.0], &dropped));
    }

    #[test]
    fn process_interleaved_downmixes_and_resamples() {
        let (tx, mut rx) = mpsc::channel::<Vec<f32>>(4);
        let dropped = AtomicU64::new(0);
        // Stereo 48 kHz: L=1.0, R=0.0 repeated → mono 0.5, resampled to 16 kHz.
        let stereo: Vec<f32> = (0..480).flat_map(|_| [1.0f32, 0.0f32]).collect();
        assert!(process_interleaved(&stereo, 2, 48000, 16000, &tx, &dropped));
        let frame = rx.blocking_recv().unwrap();
        assert_eq!(frame.len(), 160); // 480 stereo frames → 480 mono @48k → 160 @16k
    }

    #[test]
    fn process_interleaved_identity_rate_keeps_length() {
        let (tx, mut rx) = mpsc::channel::<Vec<f32>>(4);
        let dropped = AtomicU64::new(0);
        let mono = vec![0.25f32; 320];
        assert!(process_interleaved(&mono, 1, 16000, 16000, &tx, &dropped));
        assert_eq!(rx.blocking_recv().unwrap().len(), 320);
    }

    #[test]
    fn capture_config_defaults_to_16k_default_device() {
        let config = CaptureConfig::default();
        assert_eq!(config.target_sample_rate, 16000);
        assert!(config.device_name.is_none());
    }

    #[test]
    fn start_capture_rejects_zero_target_rate() {
        let (tx, _rx) = mpsc::channel::<Vec<f32>>(1);
        let config = CaptureConfig {
            device_name: None,
            target_sample_rate: 0,
        };
        let err = start_capture(config, tx, CancellationToken::new()).unwrap_err();
        assert!(matches!(err, VoiceError::InvalidInput(_)), "got {err:?}");
    }
}
