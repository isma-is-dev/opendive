use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    PushToTalk,
    HandsFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    Idle,
    Listening,
    Capturing,
    Transcribing,
    Thinking,
    Speaking,
    Interrupted,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VoiceEvent {
    StateChanged {
        state: VoiceState,
        mode: VoiceMode,
    },
    SpeechStarted,
    PartialTranscript {
        text: String,
        latency_ms: u64,
    },
    FinalTranscript {
        text: String,
        language: Option<String>,
    },
    EndOfTurn,
    SpeakingStarted {
        text: String,
    },
    SpeakingFinished,
    SpeechInterrupted {
        reason: String,
    },
    EmergencyCommand {
        phrase: String,
        raw_text: String,
    },
    WakeWordDetected,
    AudioLevel {
        rms: f32,
        peak: f32,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsOptions {
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Speech rate multiplier, 1.0 is normal.
    #[serde(default = "default_rate")]
    pub rate: f32,
}

fn default_rate() -> f32 {
    1.0
}

impl Default for TtsOptions {
    fn default() -> Self {
        Self {
            voice: None,
            language: None,
            rate: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsrOptions {
    #[serde(default)]
    pub language: Option<String>,
    /// Ask engines that support it to return partial hypotheses.
    #[serde(default)]
    pub partial: bool,
}

impl Default for AsrOptions {
    fn default() -> Self {
        Self {
            language: None,
            partial: false,
        }
    }
}
