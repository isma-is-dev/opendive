//! Voice Mode engine for OpenDive.
//!
//! This crate owns everything between the microphone and a transcript, and
//! between an assistant reply and the speakers:
//!
//! - [`pcm`]: linear resampling, WAV encode/decode and level helpers.
//! - [`vad`]: an energy-based voice activity detector with an adaptive
//!   noise floor, used to segment speech from a captured stream.
//! - [`capture`]: `cpal` microphone capture on a dedicated thread, mixed to
//!   mono and resampled to 16 kHz before it reaches the caller.
//! - [`asr`]: speech-to-text adapters — an OpenAI-compatible HTTP client
//!   (whisper.cpp server, faster-whisper-server, speaches, OpenAI), a
//!   `whisper.cpp` CLI adapter, the local Hex service, and a scripted test
//!   double.
//! - [`tts`]: text-to-speech adapters — a mock, an OpenAI-compatible HTTP
//!   client, Windows SAPI (experimental) and command-line engines
//!   (`say`, `espeak-ng`, `piper`) where the platform provides them.
//! - [`playback`]: audio playback through `rodio`, interruptible through a
//!   [`tokio_util::sync::CancellationToken`], plus a mock for tests.
//! - [`wake`]: wake-word detection on transcripts.
//! - [`session`]: the voice turn controller (transcribe → emergency check →
//!   wake gating), a streaming transcriber, push-to-talk/hands-free state
//!   machine and a speak-with-barge-in helper.
//!
//! No function in this crate opens a microphone or a speaker during tests:
//! hardware paths are exercised only by the integration code that wires a
//! real capture/playback pair in, never by the unit suite.

pub mod asr;
pub mod capture;
pub mod echo_local;
pub mod pcm;
pub mod playback;
pub mod session;
pub mod tts;
pub mod vad;
pub mod wake;

pub use asr::{
    AsrEngine, HexProbe, HexServiceAsr, OpenAiCompatibleAsr, ScriptedAsr, ScriptedAsrCall,
    Transcript, WhisperCliAsr,
};
pub use capture::{list_input_devices, start_capture, CaptureConfig, CaptureHandle};
pub use echo_local::EchoLocalSpeech;
pub use pcm::{boost_for_asr, decode_wav, encode_wav, resample_linear, rms, to_16k_mono};
pub use playback::{MockPlayback, Playback, PlaybackOutcome, RodioPlayback};
pub use session::{
    speak_with_barge_in, StreamEvent, StreamingTranscriber, TurnOutcome, VoiceController,
    VoiceInput, VoiceStateMachine,
};
pub use tts::{
    AudioClip, CommandTtsInfo, EspeakTts, MacSayTts, MockTts, OpenAiCompatibleTts, PiperTts,
    TtsEngine, WindowsSapiTts,
};
pub use vad::{EnergyVad, VadConfig, VadEvent};
pub use wake::{WakeWordMatcher, WakeWordResult};

/// Convenience re-exports of the shared protocol voice contracts.
pub use companion_protocol::{AsrOptions, AudioDeviceInfo, TtsOptions, VoiceMode, VoiceState};

/// Errors returned by the voice engine.
///
/// Variants are deliberately coarse so callers can branch on the kind of
/// failure (no device, provider down, unsupported platform) without parsing
/// messages. Messages stay human-readable for logs and UI surfacing.
#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("audio error: {0}")]
    Audio(String),
    #[error("provider error: {0}")]
    Provider(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Look up an executable by name in `PATH` (with `.exe` on Windows).
///
/// Returns the first existing file, which is how the CLI/TTS adapters decide
/// whether an optional external binary is available at runtime.
pub(crate) fn find_in_path(program: &str) -> Option<std::path::PathBuf> {
    let direct = std::path::Path::new(program);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let exe_name = if cfg!(windows) && !program.ends_with(".exe") {
        format!("{program}.exe")
    } else {
        program.to_string()
    };
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for candidate in [dir.join(&exe_name), dir.join(program)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Trim a provider response body before embedding it in an error message.
pub(crate) fn truncate_for_error(text: &str) -> String {
    const MAX: usize = 300;
    if text.chars().count() <= MAX {
        text.to_string()
    } else {
        let cut: String = text.chars().take(MAX).collect();
        format!("{cut}…")
    }
}
