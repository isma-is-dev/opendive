use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use companion_protocol::{
    AsrOptions, CompanionEvent, TtsOptions, VoiceEvent, VoiceMode, VoiceState,
};
use companion_security::match_emergency;
use companion_voice::{
    start_capture, AsrEngine, CaptureConfig, CaptureHandle, EnergyVad, EspeakTts, HexServiceAsr,
    MacSayTts, OpenAiCompatibleAsr, OpenAiCompatibleTts, PiperTts, Playback, PlaybackOutcome,
    StreamingTranscriber, TtsEngine, TurnOutcome, VadConfig, VadEvent, VoiceController,
    WakeWordMatcher, WhisperCliAsr, WindowsSapiTts,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{ChatSendRequest, Companion, RuntimeError, RuntimeResult, VoiceSettings};

/// Publish a voice protocol event wrapped in the unified event enum.
trait PublishVoiceEvent {
    fn publish_voice(&self, event: VoiceEvent);
}

impl PublishVoiceEvent for companion_events::EventBus {
    fn publish_voice(&self, event: VoiceEvent) {
        self.publish(CompanionEvent::Voice { event });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceInputStatus {
    Detected,
    NoneReported,
    Unavailable,
}

impl VoiceInputStatus {
    pub fn detail(self) -> &'static str {
        match self {
            Self::Detected => "The audio system reported inputs; recording was not tested.",
            Self::NoneReported => "The audio system reported no microphone inputs.",
            Self::Unavailable => {
                "Could not check microphone inputs. Check the system audio settings and try again."
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDevices {
    pub inputs: Vec<VoiceDevice>,
    pub outputs: Vec<VoiceDevice>,
    pub input_status: VoiceInputStatus,
}

impl VoiceDevices {
    /// Query the local audio backend without starting a stream, reading
    /// samples, connecting to an ASR provider, or changing permissions.
    pub async fn probe_inputs() -> Self {
        match tokio::task::spawn_blocking(companion_voice::list_input_devices).await {
            Ok(devices) => Self::from_inputs(devices),
            Err(_) => Self::from_inputs(Err(companion_voice::VoiceError::Audio(
                "input probe worker failed".into(),
            ))),
        }
    }

    fn from_inputs(
        devices: Result<Vec<companion_voice::AudioDeviceInfo>, companion_voice::VoiceError>,
    ) -> Self {
        let (input_status, inputs) = match devices {
            Ok(devices) if !devices.is_empty() => (
                VoiceInputStatus::Detected,
                devices
                    .into_iter()
                    .map(|d| VoiceDevice {
                        id: d.id,
                        name: d.name,
                        is_default: d.is_default,
                    })
                    .collect(),
            ),
            Ok(_) => (VoiceInputStatus::NoneReported, Vec::new()),
            Err(_) => (VoiceInputStatus::Unavailable, Vec::new()),
        };
        Self {
            inputs,
            outputs: Vec::new(),
            input_status,
        }
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use companion_voice::{AudioDeviceInfo, VoiceError};

    #[test]
    fn input_status_distinguishes_empty_error_and_reported_devices() {
        let empty = VoiceDevices::from_inputs(Ok(Vec::new()));
        let failed = VoiceDevices::from_inputs(Err(VoiceError::Audio("private OS details".into())));
        let detected = VoiceDevices::from_inputs(Ok(vec![AudioDeviceInfo {
            id: "fixture".into(),
            name: "Test input".into(),
            is_default: true,
            kind: "microphone".into(),
        }]));
        assert!(empty.inputs.is_empty() && failed.inputs.is_empty());
        assert_eq!(empty.input_status, VoiceInputStatus::NoneReported);
        assert_eq!(failed.input_status, VoiceInputStatus::Unavailable);
        assert_eq!(detected.input_status, VoiceInputStatus::Detected);
        assert!(detected.inputs[0].is_default);
        let wire = serde_json::to_string(&failed).unwrap();
        assert!(wire.contains("unavailable"));
        assert!(!wire.contains("private OS details"));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VoiceTurnResult {
    Emergency { phrase: String },
    Reply { text: String },
    Empty,
}

pub(crate) struct VoiceRuntime {
    /// Invalidates an in-flight ASR startup when Stop or a newer start wins.
    generation: u64,
    pub mode: Option<VoiceMode>,
    pub active: bool,
    pub state: VoiceState,
    pub partial: String,
    pub last_transcript: String,
    pub asr: Option<Arc<dyn AsrEngine>>,
    pub tts: Option<Arc<dyn TtsEngine>>,
    pub playback: Arc<dyn Playback>,
    pub capture: Option<CaptureHandle>,
    pub cancel: Option<CancellationToken>,
    pub gate: Arc<AtomicBool>,
    pub speaking: bool,
    pub speak_cancel: Option<CancellationToken>,
    pub voice_session_id: Option<String>,
    pub wake: Option<WakeWordMatcher>,
    /// Companion/minimal mode: final voice transcripts become Live Mode
    /// desktop tasks (see the screen, click, type, open apps) instead of chat.
    pub live_commands: bool,
}

impl Default for VoiceRuntime {
    fn default() -> Self {
        Self {
            generation: 0,
            mode: None,
            active: false,
            state: VoiceState::Idle,
            partial: String::new(),
            last_transcript: String::new(),
            asr: None,
            tts: None,
            playback: Arc::new(companion_voice::RodioPlayback::new()),
            capture: None,
            cancel: None,
            gate: Arc::new(AtomicBool::new(false)),
            speaking: false,
            speak_cancel: None,
            voice_session_id: None,
            wake: None,
            live_commands: false,
        }
    }
}

fn env_key(var: &Option<String>) -> Option<String> {
    let name = var.clone().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub(crate) fn build_asr(
    settings: &VoiceSettings,
    offline: bool,
) -> RuntimeResult<Arc<dyn AsrEngine>> {
    match settings.asr_engine.as_str() {
        "openai_compatible" => {
            let base = settings.asr_base_url.clone().ok_or_else(|| {
                RuntimeError::Message(
                    "ASR endpoint (asrBaseUrl) is not configured in Settings → Voice".into(),
                )
            })?;
            if offline && !companion_models::url_is_local(&base) {
                return Err(
                    "the Offline profile only allows local (loopback) ASR endpoints".into(),
                );
            }
            let model = settings
                .asr_model
                .clone()
                .unwrap_or_else(|| "whisper-1".into());
            let key = env_key(&settings.asr_api_key_env).or_else(|| {
                std::env::var("OPENAI_API_KEY")
                    .ok()
                    .filter(|v| !v.is_empty())
            });
            Ok(Arc::new(OpenAiCompatibleAsr::new(base, key, model)))
        }
        "whisper_cli" => {
            let binary = settings
                .whisper_binary
                .clone()
                .unwrap_or_else(|| "whisper-cli".into());
            let model = settings.whisper_model_path.clone().ok_or_else(|| {
                RuntimeError::Message(
                    "whisperModelPath is not configured in Settings → Voice".into(),
                )
            })?;
            Ok(Arc::new(WhisperCliAsr::new(binary, model)))
        }
        "hex" => {
            let endpoint = crate::hex::discover_endpoint();
            let explicit_base = settings
                .asr_base_url
                .clone()
                .filter(|u| !u.trim().is_empty());
            let base = explicit_base
                .clone()
                .or_else(|| endpoint.as_ref().map(|e| e.base.clone()))
                .unwrap_or_else(|| "http://127.0.0.1:7777".into());
            if offline && !companion_models::url_is_local(&base) {
                return Err("the Offline profile only allows local ASR endpoints".into());
            }
            let token = env_key(&settings.asr_api_key_env).or_else(|| {
                endpoint
                    .filter(|e| explicit_base.is_none() || e.base == base)
                    .map(|e| e.token)
            });
            let model = settings
                .asr_model
                .clone()
                .filter(|m| !m.trim().is_empty())
                .or_else(crate::hex::selected_model);
            Ok(Arc::new(HexServiceAsr::new(base, token).with_model(model)))
        }
        "none" => Err(
            "Speech recognition is not configured. Install Hex (auto-detected) or choose an ASR engine in Settings -> Voice."
                .into(),
        ),
        other => Err(format!("unknown ASR engine '{other}'").into()),
    }
}

pub(crate) fn build_tts(settings: &VoiceSettings) -> RuntimeResult<Arc<dyn TtsEngine>> {
    match settings.tts_engine.as_str() {
        "windows_sapi" => {
            if !WindowsSapiTts::available() {
                return Err("Windows SAPI is not available on this system".into());
            }
            Ok(Arc::new(WindowsSapiTts::new()))
        }
        "openai_compatible" => {
            let base = settings.tts_base_url.clone().ok_or_else(|| {
                RuntimeError::Message(
                    "TTS endpoint (ttsBaseUrl) is not configured in Settings → Voice".into(),
                )
            })?;
            let model = settings.tts_model.clone().unwrap_or_else(|| "tts-1".into());
            let key = env_key(&settings.tts_api_key_env);
            Ok(Arc::new(OpenAiCompatibleTts::new(base, key, model)))
        }
        "say" => Ok(Arc::new(MacSayTts::new())),
        "espeak" => Ok(Arc::new(EspeakTts::new())),
        "piper" => {
            let model = settings.tts_model.clone().ok_or_else(|| {
                RuntimeError::Message(
                    "piper requires ttsModel to contain the path to the .onnx voice model".into(),
                )
            })?;
            Ok(Arc::new(PiperTts::new(model)))
        }
        "none" => Err("Speech output is disabled (ttsEngine = none)".into()),
        other => Err(format!("unknown TTS engine '{other}'").into()),
    }
}

fn hex_autodetect_allowed() -> bool {
    !matches!(
        std::env::var("OPENDIVE_DISABLE_HEX_AUTODETECT").as_deref(),
        Ok("1")
    )
}

async fn wait_for_hex_endpoint() -> bool {
    for _ in 0..40 {
        if let Some(ep) = crate::hex::discover_endpoint() {
            if crate::hex::capabilities(&ep).await.is_some() {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    false
}

impl Companion {
    /// If no ASR engine was configured yet and Hex is installed, launch/wait
    /// for Hex and persist `asrEngine = "hex"` automatically. Also makes sure
    /// a configured Hex engine is actually running before starting capture.
    async fn prepare_voice_asr(&self, settings: &mut VoiceSettings) -> RuntimeResult<()> {
        let engine = settings.asr_engine.trim().to_ascii_lowercase();
        let custom_base = settings
            .asr_base_url
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let auto_hex = engine == "none" && hex_autodetect_allowed() && crate::hex::is_installed();
        if engine != "hex" && !auto_hex {
            return Ok(());
        }
        let mut hex_ready = false;
        if !custom_base {
            if let Some(ep) = crate::hex::discover_endpoint() {
                if crate::hex::capabilities(&ep).await.is_some() {
                    hex_ready = true;
                }
            }
            if !hex_ready && crate::hex::is_installed() {
                match crate::hex::launch_installed() {
                    Ok(()) => {
                        hex_ready = wait_for_hex_endpoint().await;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "could not launch Hex for voice ASR");
                    }
                }
            }
        }
        if auto_hex && (hex_ready || custom_base) {
            settings.asr_engine = "hex".into();
            let changed = {
                let mut cfg = self.config.write().unwrap_or_else(|e| e.into_inner());
                if cfg.voice.asr_engine == "none" {
                    cfg.voice.asr_engine = "hex".into();
                    let saved = cfg.save(&self.config_path);
                    tracing::info!(
                        saved = saved.is_ok(),
                        "auto-detected Hex; enabled it as speech-recognition engine"
                    );
                    true
                } else {
                    false
                }
            };
            if changed {
                self.events.publish(CompanionEvent::SettingsChanged);
            }
        } else if engine == "hex" && !custom_base && !hex_ready {
            tracing::warn!("Hex ASR selected but its local API is not responding");
            return Err(RuntimeError::Message(
                "Hex is installed but its local API is not responding. Open Hex once or choose another ASR in Settings -> Voice.".into(),
            ));
        }
        Ok(())
    }

    pub async fn voice_start(
        &self,
        mode: VoiceMode,
        language: Option<String>,
    ) -> RuntimeResult<()> {
        self.await_audio_ready().await?;
        let generation = self.reset_voice_capture().await;
        self.require_audio_enabled()?;
        let config = self.config();
        let offline = config.execution.profile == companion_protocol::ExecutionProfile::Offline;
        let mut voice_settings = config.voice.clone();
        self.prepare_voice_asr(&mut voice_settings).await?;
        let asr = match build_asr(&voice_settings, offline) {
            Ok(asr) => asr,
            Err(err) => {
                tracing::warn!(error = %err, "voice_start could not build an ASR engine");
                return Err(err);
            }
        };
        let tts = build_tts(&config.voice).ok();
        let wake = if config.voice.wake_word_enabled {
            Some(WakeWordMatcher::new(None))
        } else {
            None
        };
        self.require_audio_enabled()?;
        if self.voice.lock().await.generation != generation {
            return Err("voice startup was cancelled".into());
        }
        let (tx, rx) = mpsc::channel::<Vec<f32>>(64);
        let cancel = CancellationToken::new();
        let capture = start_capture(
            CaptureConfig {
                device_name: config.voice.microphone.clone(),
                target_sample_rate: 16000,
            },
            tx,
            cancel.clone(),
        )
        .map_err(|e| RuntimeError::Message(format!("microphone error: {e}")))?;
        let gate = Arc::new(AtomicBool::new(mode == VoiceMode::HandsFree));
        {
            let mut v = self.voice.lock().await;
            // CaptureHandle cancels its worker on drop. Never install a
            // device that finished opening after a stop or another start.
            self.require_audio_enabled()?;
            if v.generation != generation {
                return Err("voice startup was cancelled".into());
            }
            v.asr = Some(asr);
            v.tts = tts;
            v.mode = Some(mode);
            v.active = true;
            v.state = VoiceState::Listening;
            v.cancel = Some(cancel.clone());
            v.capture = Some(capture);
            v.gate = gate.clone();
            v.wake = wake;
            v.partial.clear();
            self.events.publish_voice(VoiceEvent::StateChanged {
                state: VoiceState::Listening,
                mode,
            });
        }
        if let Some(lang) = language {
            if !lang.trim().is_empty() {
                voice_settings.language = lang.clone();
                let mut cfg = self.config.write().unwrap_or_else(|e| e.into_inner());
                cfg.voice.language = lang;
                let _ = cfg.save(&self.config_path);
            }
        }
        // The capture loop calls back into the runtime on final transcripts.
        let companion_arc = self.self_arc().ok_or_else(|| {
            RuntimeError::Message("voice mode requires the runtime to be held in an Arc".into())
        })?;
        let events = self.events.clone();
        let emergency = self.emergency.clone();
        tokio::spawn(async move {
            voice_capture_loop(
                events,
                emergency,
                Some(companion_arc),
                mode,
                rx,
                cancel,
                gate,
                voice_settings,
            )
            .await;
        });
        Ok(())
    }

    pub async fn voice_stop(&self) -> RuntimeResult<()> {
        self.reset_voice_capture().await;
        Ok(())
    }

    async fn reset_voice_capture(&self) -> u64 {
        let (handle, mode, generation) = {
            let mut v = self.voice.lock().await;
            v.generation = v.generation.wrapping_add(1);
            v.active = false;
            v.partial.clear();
            if let Some(cancel) = v.cancel.take() {
                cancel.cancel();
            }
            if let Some(speak) = v.speak_cancel.take() {
                speak.cancel();
            }
            v.speaking = false;
            v.gate.store(false, Ordering::SeqCst);
            v.state = VoiceState::Idle;
            let handle = v.capture.take();
            let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
            (handle, mode, v.generation)
        };
        if let Some(handle) = handle {
            let _ = tokio::task::spawn_blocking(move || handle.stop()).await;
        }
        let voice = self.voice.lock().await;
        if voice.generation == generation {
            self.events.publish_voice(VoiceEvent::StateChanged {
                state: VoiceState::Idle,
                mode,
            });
        }
        generation
    }

    /// Route final voice transcripts to Live Mode desktop tasks instead of
    /// chat replies (used by the minimal orb companion).
    pub async fn voice_set_live_commands(&self, enabled: bool) {
        self.voice.lock().await.live_commands = enabled;
    }

    /// Stable conversation session for continuous voice interactions, so
    /// follow-up utterances ("mejor LinkedIn", "no, en verde") stay in the
    /// same DesktopInteractionSession instead of spawning a new chat each time.
    pub(crate) async fn voice_live_session_id(&self) -> Option<String> {
        let existing = { self.voice.lock().await.voice_session_id.clone() };
        if let Some(id) = existing {
            if self.get_session(&id).ok().flatten().is_some() {
                return Some(id);
            }
        }
        let summary = self.create_session(Some("Voice"), false, None).ok()?;
        let mut v = self.voice.lock().await;
        if v.voice_session_id.is_none() {
            v.voice_session_id = Some(summary.id.clone());
        }
        Some(v.voice_session_id.clone().unwrap_or(summary.id))
    }

    pub async fn voice_push(&self, pressed: bool) -> RuntimeResult<()> {
        let mut v = self.voice.lock().await;
        if pressed {
            self.require_audio_enabled()?;
        }
        if !v.active {
            return Err("voice mode is not active".into());
        }
        v.gate.store(pressed, Ordering::SeqCst);
        if pressed {
            v.state = VoiceState::Listening;
            let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
            drop(v);
            self.events.publish_voice(VoiceEvent::StateChanged {
                state: VoiceState::Listening,
                mode,
            });
        }
        Ok(())
    }

    pub async fn voice_devices(&self) -> VoiceDevices {
        VoiceDevices::probe_inputs().await
    }

    pub async fn voice_snapshot(&self) -> (VoiceState, bool, String, String, bool) {
        let v = self.voice.lock().await;
        (
            v.state,
            v.active,
            v.partial.clone(),
            v.last_transcript.clone(),
            v.speaking,
        )
    }

    pub async fn speak_text(self: &Arc<Self>, text: String) -> RuntimeResult<()> {
        self.await_audio_ready().await?;
        let generation = self.voice.lock().await.generation;
        self.speak_for_generation(text, generation).await
    }

    async fn speak_for_generation(
        self: &Arc<Self>,
        text: String,
        generation: u64,
    ) -> RuntimeResult<()> {
        self.require_audio_enabled()?;
        let trimmed: String = text.trim().chars().take(1500).collect();
        if trimmed.is_empty() {
            return Ok(());
        }
        let config = self.config();
        let (tts, playback) = {
            let v = self.voice.lock().await;
            if v.generation != generation {
                return Ok(());
            }
            (v.tts.clone(), v.playback.clone())
        };
        let tts = match tts {
            Some(t) => t,
            None => build_tts(&config.voice)?,
        };
        let token = CancellationToken::new();
        {
            let mut v = self.voice.lock().await;
            self.require_audio_enabled()?;
            if v.generation != generation {
                return Ok(());
            }
            // Cancel and replace under the same lock. The old worker can
            // finish later but must never clear its successor's Stop handle.
            if let Some(previous) = v.speak_cancel.replace(token.clone()) {
                previous.cancel();
            }
            v.speaking = true;
            v.state = VoiceState::Speaking;
            self.events.publish_voice(VoiceEvent::SpeakingStarted {
                text: trimmed.clone(),
            });
        }
        let options = TtsOptions {
            voice: config.voice.tts_voice.clone(),
            language: Some(config.voice.language.clone()),
            rate: config.voice.speech_rate,
        };
        let result = companion_voice::speak_with_barge_in(
            tts.as_ref(),
            playback.as_ref(),
            &trimmed,
            &options,
            token.clone(),
        )
        .await;
        let mut v = self.voice.lock().await;
        if token.is_cancelled() || v.generation != generation {
            return Ok(());
        }
        v.speaking = false;
        v.speak_cancel = None;
        v.state = if v.active {
            VoiceState::Listening
        } else {
            VoiceState::Idle
        };
        match result {
            Ok(PlaybackOutcome::Finished) => {
                self.events.publish_voice(VoiceEvent::SpeakingFinished)
            }
            Ok(PlaybackOutcome::Interrupted) => {
                self.events.publish_voice(VoiceEvent::SpeechInterrupted {
                    reason: "interrupted".into(),
                })
            }
            Err(err) => self.events.publish_voice(VoiceEvent::Error {
                message: err.to_string(),
            }),
        }
        Ok(())
    }

    /// Called after a chat assistant message completes. Speaks it only when
    /// Voice Mode is active and the user enabled spoken replies.
    pub(crate) async fn maybe_speak_chat_reply(
        self: &Arc<Self>,
        session_id: &str,
        message_id: &str,
    ) {
        let config = self.config();
        if !config.voice.speak_responses {
            return;
        }
        let generation = {
            let v = self.voice.lock().await;
            if !v.active {
                return;
            }
            v.generation
        };
        let content = match self.get_session(session_id) {
            Ok(Some(detail)) => detail
                .messages
                .into_iter()
                .find(|m| m.id == message_id)
                .map(|m| m.content)
                .unwrap_or_default(),
            _ => return,
        };
        if content.trim().is_empty() {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let _ = this.speak_for_generation(content, generation).await;
        });
    }

    /// Process a final transcript (from the microphone pipeline or a text
    /// simulation). Emergency phrases are matched locally before any model.
    pub async fn process_voice_transcript(
        self: &Arc<Self>,
        text: &str,
    ) -> RuntimeResult<VoiceTurnResult> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(VoiceTurnResult::Empty);
        }
        if let Some(phrase) = match_emergency(trimmed) {
            self.emergency.trigger(format!("voice: {phrase}"));
            self.events.publish_voice(VoiceEvent::EmergencyCommand {
                phrase: phrase.to_string(),
                raw_text: trimmed.to_string(),
            });
            return Ok(VoiceTurnResult::Emergency {
                phrase: phrase.to_string(),
            });
        }
        self.await_audio_ready().await?;
        match self.run_voice_chat(trimmed).await? {
            Some(reply) => Ok(VoiceTurnResult::Reply { text: reply }),
            None => Ok(VoiceTurnResult::Empty),
        }
    }

    async fn run_voice_chat(self: &Arc<Self>, text: &str) -> RuntimeResult<Option<String>> {
        let session_id = {
            let v = self.voice.lock().await;
            v.voice_session_id.clone()
        };
        let session_id = match session_id {
            Some(id) => id,
            None => {
                let summary = self.create_session(Some("Voice"), false, None)?;
                let mut v = self.voice.lock().await;
                v.voice_session_id = Some(summary.id.clone());
                summary.id
            }
        };
        let mut rx = self.events.subscribe();
        // Spoken action requests ("abre infojobs", "metete en infojobs",
        // "lee la pantalla"...) run through the same desktop agent as the main
        // assistant instead of producing a chat reply that refuses to act.
        {
            // Unified voice path: every utterance is offered to the desktop
            // agent first (deterministic intents or the tool-calling planner),
            // so questions and actions both work; if no tool-capable model is
            // available we fall back to plain streaming chat below.
            if let Ok(info) = self
                .start_live(Some(session_id.clone()), text.to_string())
                .await
            {
                let task_id = info.task.id;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
                loop {
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        self.events.publish_voice(VoiceEvent::Error {
                            message: "timed out waiting for desktop task".into(),
                        });
                        return Ok(None);
                    }
                    match tokio::time::timeout(remaining, rx.recv()).await {
                        Err(_) => continue,
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                        Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                            return Ok(None)
                        }
                        Ok(Ok(envelope)) => match envelope.event {
                            CompanionEvent::TaskFinished {
                                task_id: finished,
                                summary,
                                ..
                            } if finished == task_id => return Ok(Some(summary)),
                            CompanionEvent::EmergencyStop { active: true, .. } => return Ok(None),
                            _ => {}
                        },
                    }
                }
            }
        }
        let response = self
            .send_chat(ChatSendRequest {
                session_id: Some(session_id.clone()),
                content: text.to_string(),
                attachments: Vec::new(),
                model: None,
                ephemeral: false,
            })
            .await?;
        let _ = response;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                self.events.publish_voice(VoiceEvent::Error {
                    message: "timed out waiting for reply".into(),
                });
                return Ok(None);
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Err(_) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return Ok(None),
                Ok(Ok(envelope)) => match envelope.event {
                    CompanionEvent::MessageCompleted {
                        session_id: sid,
                        content,
                        ..
                    } if sid == session_id => {
                        return Ok(Some(content));
                    }
                    CompanionEvent::MessageFailed {
                        session_id: sid,
                        error,
                        ..
                    } if sid == session_id => {
                        self.events
                            .publish_voice(VoiceEvent::Error { message: error });
                        return Ok(None);
                    }
                    CompanionEvent::GenerationCancelled {
                        session_id: sid, ..
                    } if sid == session_id => {
                        return Ok(None);
                    }
                    CompanionEvent::EmergencyStop { active: true, .. } => return Ok(None),
                    _ => {}
                },
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn voice_capture_loop(
    events: companion_events::EventBus,
    emergency: companion_security::EmergencyStop,
    companion: Option<Arc<Companion>>,
    mode: VoiceMode,
    mut rx: mpsc::Receiver<Vec<f32>>,
    cancel: CancellationToken,
    gate: Arc<AtomicBool>,
    settings: VoiceSettings,
) {
    let mut vad = EnergyVad::new(VadConfig::default());
    let mut segment: Vec<f32> = Vec::new();
    let mut speech_active = false;
    let mut level_counter: u32 = 0;
    // Cancellation token of the turn currently being transcribed/answered.
    // A new user utterance cancels it so continuous mode stays interruptible.
    let mut current_turn: Option<CancellationToken> = None;

    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            frame = rx.recv() => {
                let Some(frame) = frame else { break };
                level_counter += 1;
                if level_counter >= 2 {
                    level_counter = 0;
                    let level = companion_voice::rms(&frame);
                    events.publish_voice(VoiceEvent::AudioLevel { rms: level, peak: level.min(1.0) });
                }
                if !gate.load(Ordering::SeqCst) {
                    if speech_active {
                        speech_active = false;
                        let finished = std::mem::take(&mut segment);
                        if finished.len() >= 1600 {
                            if let Some(companion) = &companion {
                                spawn_voice_segment(companion, &events, &emergency, &settings, finished, 16000, &cancel, &mut current_turn);
                            }
                        }
                    }
                    continue;
                }
                let frame_events = vad.push_frame(&frame);
                let mut started = false;
                let mut ended = false;
                for ev in frame_events {
                    match ev {
                        VadEvent::SpeechStart => started = true,
                        VadEvent::SpeechEnd { .. } => ended = true,
                    }
                }
                if started {
                    speech_active = true;
                    segment.clear();
                    segment.extend_from_slice(&frame);
                    // The user started speaking: take control immediately.
                    // Cancel any previous voice turn and, if the assistant is
                    // thinking/transcribing/speaking, cancel it (barge-in) and
                    // steer to the new utterance. Capture keeps running so the
                    // always-listening mode never blocks on a reply.
                    if let Some(turn) = current_turn.take() {
                        turn.cancel();
                    }
                    if let Some(companion) = &companion {
                        let (was_speaking, was_thinking) = {
                            let mut v = companion.voice.lock().await;
                            if !v.active || cancel.is_cancelled() || emergency.is_triggered() {
                                break;
                            }
                            let was_speaking = v.speaking;
                            let was_thinking = matches!(v.state, VoiceState::Transcribing | VoiceState::Thinking);
                            v.state = VoiceState::Capturing;
                            v.speaking = false;
                            if let Some(token) = v.speak_cancel.take() {
                                token.cancel();
                            }
                            (was_speaking, was_thinking)
                        };
                        if was_thinking {
                            // A new spoken instruction supersedes the in-flight reply.
                            companion.cancel_all_chat_generations().await;
                        }
                        if cancel.is_cancelled() || emergency.is_triggered() {
                            break;
                        }
                        if was_speaking || was_thinking {
                            events.publish_voice(VoiceEvent::SpeechInterrupted {
                                reason: if was_speaking {
                                    "barge-in: user started speaking".into()
                                } else {
                                    "interrupted by user speech".into()
                                },
                            });
                        }
                        let (mode_current, state_owner) = {
                            let v = companion.voice.lock().await;
                            (v.mode.unwrap_or(mode), v.active)
                        };
                        if state_owner {
                            events.publish_voice(VoiceEvent::StateChanged {
                                state: VoiceState::Capturing,
                                mode: mode_current,
                            });
                        }
                    }
                    events.publish_voice(VoiceEvent::SpeechStarted);
                } else if speech_active {
                    segment.extend_from_slice(&frame);
                }
                if ended && speech_active {
                    speech_active = false;
                    let finished = std::mem::take(&mut segment);
                    if finished.len() >= 1600 {
                        events.publish_voice(VoiceEvent::EndOfTurn);
                        if let Some(companion) = &companion {
                            spawn_voice_segment(companion, &events, &emergency, &settings, finished, 16000, &cancel, &mut current_turn);
                        }
                    }
                }
            }
        }
    }
    let _ = mode;
    let _ = companion;
}

/// Run transcription + reply for one speech segment in the background so the
/// capture loop keeps listening (continuous mode, barge-in and steering).
#[allow(clippy::too_many_arguments)]
fn spawn_voice_segment(
    companion: &Arc<Companion>,
    events: &companion_events::EventBus,
    emergency: &companion_security::EmergencyStop,
    settings: &VoiceSettings,
    segment: Vec<f32>,
    sample_rate: u32,
    cancel: &CancellationToken,
    current_turn: &mut Option<CancellationToken>,
) {
    let turn_cancel = CancellationToken::new();
    *current_turn = Some(turn_cancel.clone());
    let companion = companion.clone();
    let events = events.clone();
    let emergency = emergency.clone();
    let settings = settings.clone();
    let cancel = cancel.clone();
    tokio::spawn(async move {
        handle_voice_segment(
            &companion,
            &events,
            &emergency,
            &settings,
            segment,
            sample_rate,
            &cancel,
            &turn_cancel,
        )
        .await;
    });
}

#[allow(clippy::too_many_arguments)]
async fn handle_voice_segment(
    companion: &Arc<Companion>,
    events: &companion_events::EventBus,
    emergency: &companion_security::EmergencyStop,
    settings: &VoiceSettings,
    segment: Vec<f32>,
    sample_rate: u32,
    cancel: &CancellationToken,
    turn_cancel: &CancellationToken,
) {
    let cancelled = || cancel.is_cancelled() || turn_cancel.is_cancelled();
    let stale = || cancelled() || emergency.is_triggered();
    let asr = {
        let mut v = companion.voice.lock().await;
        if !v.active || stale() {
            return;
        }
        let Some(asr) = v.asr.clone() else {
            events.publish_voice(VoiceEvent::Error {
                message: "no ASR engine configured".into(),
            });
            return;
        };
        v.state = VoiceState::Transcribing;
        v.partial.clear();
        events.publish_voice(VoiceEvent::StateChanged {
            state: v.state,
            mode: v.mode.unwrap_or(VoiceMode::PushToTalk),
        });
        asr
    };
    let options = AsrOptions {
        language: Some(settings.language.clone()).filter(|s| !s.trim().is_empty()),
        partial: true,
    };
    let chunk_size = (sample_rate as usize / 10).max(160); // 100 ms chunks for partials
    let chunks: Vec<Vec<f32>> = segment.chunks(chunk_size).map(|c| c.to_vec()).collect();
    let chunk_count = chunks.len();

    // Use the controller for a clean single-shot path when there is only one
    // chunk, otherwise stream partials through the transcriber.
    let recognize = async {
        if chunk_count <= 1 {
            let controller = VoiceController::new(asr.clone(), None);
            controller
                .transcribe_segment(&segment, sample_rate, &options, emergency)
                .await
        } else {
            let transcriber =
                StreamingTranscriber::new(asr.clone(), settings.partial_interval_ms.max(100));
            transcriber
                .transcribe_streaming(
                    chunks,
                    sample_rate,
                    &options,
                    |partial| {
                        if stale() {
                            return;
                        }
                        events.publish_voice(VoiceEvent::PartialTranscript {
                            text: partial.to_string(),
                            latency_ms: 0,
                        });
                    },
                    emergency,
                )
                .await
        }
    };
    // Do not wait for a slow recognizer to return or request further chunks
    // once the user has interrupted this turn or stopped the microphone.
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => return,
        _ = turn_cancel.cancelled() => return,
        result = recognize => result,
    };
    if cancelled()
        || (emergency.is_triggered() && !matches!(outcome, Ok(TurnOutcome::Emergency { .. })))
    {
        return;
    }
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(err) => {
            let mut v = companion.voice.lock().await;
            if v.active && !stale() {
                events.publish_voice(VoiceEvent::Error {
                    message: err.to_string(),
                });
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                events.publish_voice(VoiceEvent::StateChanged {
                    state: VoiceState::Listening,
                    mode,
                });
            }
            return;
        }
    };

    match outcome {
        TurnOutcome::Emergency { phrase, raw_text } => {
            // The transcriber already triggered the emergency latch.
            let _ = emergency;
            events.publish_voice(VoiceEvent::EmergencyCommand {
                phrase: phrase.clone(),
                raw_text,
            });
            let _ = companion.voice_stop().await;
        }
        TurnOutcome::Empty => {
            let mut v = companion.voice.lock().await;
            if v.active && !stale() {
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                events.publish_voice(VoiceEvent::StateChanged {
                    state: VoiceState::Listening,
                    mode,
                });
            }
        }
        TurnOutcome::UserUtterance { text, language } => {
            let gated = {
                let mut v = companion.voice.lock().await;
                if !v.active || stale() {
                    return;
                }
                events.publish_voice(VoiceEvent::FinalTranscript {
                    text: text.clone(),
                    language,
                });
                v.last_transcript = text.clone();
                v.partial.clear();
                v.state = VoiceState::Thinking;
                // The streaming path also needs the configured wake filter.
                match &v.wake {
                    Some(wake) => match wake.detect(&text) {
                        companion_voice::WakeWordResult::Detected { remainder }
                            if !remainder.is_empty() =>
                        {
                            Some(remainder)
                        }
                        _ => None,
                    },
                    None => Some(text.clone()),
                }
            };
            if let Some(utterance) = gated {
                if let Some(phrase) = match_emergency(&utterance) {
                    companion.emergency.trigger(format!("voice: {phrase}"));
                    events.publish_voice(VoiceEvent::EmergencyCommand {
                        phrase: phrase.to_string(),
                        raw_text: utterance,
                    });
                    let _ = companion.voice_stop().await;
                    return;
                }
                // A newer spoken instruction supersedes any still-running work.
                companion.cancel_all_chat_generations().await;
                let live_commands = companion.voice.lock().await.live_commands;
                if stale() {
                    return;
                }
                if live_commands {
                    // Minimal companion mode: talk to the desktop, not a chat,
                    // preserving the same interaction session across utterances.
                    let _ = companion.cancel_live().await;
                    let session_id = companion.voice_live_session_id().await;
                    if stale() {
                        return;
                    }
                    if let Err(err) = companion.start_live(session_id, utterance).await {
                        events.publish_voice(VoiceEvent::Error {
                            message: err.to_string(),
                        });
                    }
                } else if let Err(err) = companion.run_voice_chat(&utterance).await {
                    events.publish_voice(VoiceEvent::Error {
                        message: err.to_string(),
                    });
                }
            }
            let mut v = companion.voice.lock().await;
            if v.active && !v.speaking && !stale() {
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                events.publish_voice(VoiceEvent::StateChanged {
                    state: VoiceState::Listening,
                    mode,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_computer::testing::MockPlatform;
    use companion_platform::PlatformBackend;
    use companion_voice::ScriptedAsr;

    #[derive(Default)]
    struct DelayedAsr {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl AsrEngine for DelayedAsr {
        fn name(&self) -> &str {
            "delayed-mock"
        }
        async fn transcribe(
            &self,
            _: &[f32],
            _: u32,
            _: &AsrOptions,
        ) -> Result<companion_voice::Transcript, companion_voice::VoiceError> {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(companion_voice::Transcript {
                text: "obsolete private preview".into(),
                language: None,
                duration_ms: 0,
            })
        }
    }

    #[tokio::test]
    async fn stale_streaming_preview_cannot_reach_a_new_capture() {
        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        let asr = Arc::new(DelayedAsr::default());
        let cancel = CancellationToken::new();
        let turn = CancellationToken::new();
        let mut settings = companion.config().voice;
        settings.partial_interval_ms = 100;
        let mut events = companion.events().subscribe();
        {
            let mut voice = companion.voice.lock().await;
            voice.active = true;
            voice.asr = Some(asr.clone());
            voice.cancel = Some(cancel.clone());
        }
        let current = companion.clone();
        let old_turn = turn.clone();
        let worker = tokio::spawn(async move {
            handle_voice_segment(
                &current,
                current.events(),
                &current.emergency,
                &settings,
                vec![0.1; 3200],
                16000,
                &cancel,
                &old_turn,
            )
            .await;
        });
        tokio::time::timeout(Duration::from_secs(2), asr.entered.notified())
            .await
            .expect("partial recognition has started");
        turn.cancel();
        companion.voice.lock().await.state = VoiceState::Capturing;
        asr.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("a cancelled turn must not wait for final recognition")
            .unwrap();
        assert_eq!(companion.voice_snapshot().await.0, VoiceState::Capturing);
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event.event,
                CompanionEvent::Voice {
                    event: VoiceEvent::PartialTranscript { .. }
                        | VoiceEvent::FinalTranscript { .. }
                } | CompanionEvent::TaskCreated { .. }
            ));
        }
    }

    #[tokio::test]
    async fn stale_playback_completion_cannot_clear_or_orphan_its_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        {
            let mut voice = companion.voice.lock().await;
            voice.tts = Some(Arc::new(companion_voice::MockTts::new()));
            voice.playback = Arc::new(companion_voice::MockPlayback::with_duration(
                Duration::from_secs(30),
            ));
        }
        let mut events = companion.events().subscribe();
        let mut workers = Vec::new();
        for phrase in ["first", "replacement"] {
            let current = companion.clone();
            workers.push(tokio::spawn(async move {
                current.speak_text(phrase.into()).await
            }));
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if matches!(events.recv().await.unwrap().event,
                        CompanionEvent::Voice { event: VoiceEvent::SpeakingStarted { text } } if text == phrase) {
                        break;
                    }
                }
            }).await.expect("mock playback must start");
        }
        tokio::time::timeout(Duration::from_secs(2), workers.remove(0))
            .await
            .expect("replaced playback must return")
            .unwrap()
            .unwrap();
        assert!(
            companion.voice_snapshot().await.4,
            "replacement is still speaking"
        );
        companion.voice_stop().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), workers.remove(0))
            .await
            .expect("Stop still owns the replacement")
            .unwrap()
            .unwrap();
        assert_eq!(companion.voice_snapshot().await.0, VoiceState::Idle);
    }

    #[tokio::test]
    async fn immediate_clear_cannot_skip_stopping_the_previous_capture() {
        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        let mic = CancellationToken::new();
        {
            let mut voice = companion.voice.lock().await;
            voice.active = true;
            voice.cancel = Some(mic.clone());
            voice.state = VoiceState::Listening;
        }
        let mut events = companion.events().subscribe();
        // Both writes happen before the watcher can run on this thread.
        companion.emergency_stop();
        companion.clear_emergency();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(
                    events.recv().await.unwrap().event,
                    CompanionEvent::EmergencyStop { active: false, .. }
                ) {
                    break;
                }
            }
        })
        .await
        .expect("clear notification");
        assert!(
            mic.is_cancelled(),
            "the stop transition must not be coalesced away"
        );
        assert!(!companion.voice_snapshot().await.1);
        assert!(companion.require_audio_enabled().is_ok());
    }

    #[tokio::test]
    async fn emergency_cancels_audio_workers_and_requires_an_explicit_restart() {
        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        let mic = CancellationToken::new();
        let speaker = CancellationToken::new();
        let guide = CancellationToken::new();
        let gate = Arc::new(AtomicBool::new(true));
        {
            // Pure runtime state: no capture device, speaker or network.
            let mut voice = companion.voice.lock().await;
            voice.active = true;
            voice.state = VoiceState::Speaking;
            voice.speaking = true;
            voice.partial = "private partial".into();
            voice.cancel = Some(mic.clone());
            voice.speak_cancel = Some(speaker.clone());
            voice.gate = gate.clone();
        }
        *companion.guide_cancel.lock().await = Some(guide.clone());
        let mut events = companion.events().subscribe();
        companion.emergency_stop();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let event = events.recv().await.unwrap().event;
                if matches!(event, CompanionEvent::EmergencyStop { active: true, .. }) {
                    break;
                }
            }
        })
        .await
        .expect("runtime must acknowledge the emergency");
        assert!(mic.is_cancelled() && speaker.is_cancelled() && guide.is_cancelled());
        assert!(!gate.load(Ordering::SeqCst));
        let (phase, listening, partial, _, speaking) = companion.voice_snapshot().await;
        assert_eq!(phase, VoiceState::Idle);
        assert!(!listening && !speaking && partial.is_empty());
        assert!(companion.require_audio_enabled().is_err());
        assert!(companion.voice_push(true).await.is_err());
        companion.clear_emergency();
        assert!(companion.require_audio_enabled().is_ok());
        assert!(
            !companion.voice_snapshot().await.1,
            "clearing is not consent to restart"
        );
    }

    #[tokio::test]
    async fn companion_live_commands_route_voice_utterance_to_live_mode() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Arc::new(MockPlatform::new());
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(platform.clone() as Arc<dyn PlatformBackend>),
        )
        .unwrap();
        let settings = companion.config().voice;
        {
            let mut v = companion.voice.lock().await;
            v.active = true;
            v.mode = Some(VoiceMode::HandsFree);
            v.live_commands = true;
            v.wake = None;
            v.asr = Some(Arc::new(ScriptedAsr::from_texts(vec![
                "Abre notepad".to_string()
            ])));
        }
        let mut rx = companion.events().subscribe();
        let turn_cancel = CancellationToken::new();
        handle_voice_segment(
            &companion,
            companion.events(),
            &companion.emergency,
            &settings,
            vec![0.1_f32; 1600],
            16000,
            &CancellationToken::new(),
            &turn_cancel,
        )
        .await;
        // The deterministic Live intent opens Notepad; no chat model is used.
        let mut opened = false;
        for _ in 0..40 {
            if platform
                .opened_apps()
                .iter()
                .any(|app| app.to_lowercase().contains("notepad"))
            {
                opened = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            opened,
            "voice utterance should start a Live task (open notepad)"
        );
        let mut finished = false;
        while let Ok(item) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if let Ok(envelope) = item {
                if matches!(envelope.event, CompanionEvent::TaskFinished { .. }) {
                    finished = true;
                    break;
                }
            }
        }
        assert!(finished, "Live task started from voice should finish");
        assert!(companion.voice.lock().await.live_commands);
        companion.voice_set_live_commands(false).await;
        assert!(!companion.voice.lock().await.live_commands);
    }
}
