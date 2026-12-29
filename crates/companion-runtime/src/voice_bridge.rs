use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use companion_protocol::{
    AsrOptions, CompanionEvent, TtsOptions, VoiceEvent, VoiceMode, VoiceState,
};
use companion_security::{match_emergency, normalize_utterance};
use companion_voice::{
    start_capture, AsrEngine, CaptureConfig, CaptureHandle, EchoLocalSpeech, EnergyVad, EspeakTts,
    HexServiceAsr, MacSayTts, OpenAiCompatibleAsr, OpenAiCompatibleTts, PiperTts, Playback,
    PlaybackOutcome, TtsEngine, TurnOutcome, VadConfig, VadEvent, VoiceController, WakeWordMatcher,
    WhisperCliAsr, WindowsSapiTts,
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
    start_gate: CancellationToken,
    pub cancel: Option<CancellationToken>,
    pub gate: Arc<AtomicBool>,
    pub speaking: bool,
    pub output_muted: bool,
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
            start_gate: CancellationToken::new(),
            cancel: None,
            gate: Arc::new(AtomicBool::new(false)),
            speaking: false,
            output_muted: false,
            speak_cancel: None,
            voice_session_id: None,
            wake: None,
            live_commands: false,
        }
    }
}

/// Whole-utterance controls only. Never interpret ordinary speech, screen
/// text or model output as a request to change voice settings.
fn local_output_control(text: &str) -> Option<bool> {
    match normalize_utterance(text).as_str() {
        "mute yourself" | "be quiet" | "silencia tu voz" | "callate" => Some(true),
        "unmute yourself" | "unmute" | "vuelve a hablar" | "activa tu voz" => Some(false),
        _ => None,
    }
}

fn env_key(var: &Option<String>) -> Option<String> {
    let name = var.clone().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Keep local audio and speech requests on loopback, including when a
/// provider responds with a redirect or the system configures a proxy.
fn speech_client(base: &str, offline: bool) -> RuntimeResult<reqwest::Client> {
    let url = reqwest::Url::parse(base).map_err(|_| "Invalid speech endpoint")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Speech endpoints require HTTP or HTTPS".into());
    }
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if offline && !local {
        return Err("Offline mode requires a local speech endpoint".into());
    }
    let mut client = reqwest::Client::builder();
    if local {
        client = client
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
    }
    client
        .build()
        .map_err(|_| "Could not configure the speech client".into())
}

pub(crate) fn build_asr(
    settings: &VoiceSettings,
    offline: bool,
) -> RuntimeResult<Arc<dyn AsrEngine>> {
    match settings.asr_engine.as_str() {
        "echo_local" => Ok(Arc::new(
            EchoLocalSpeech::new(settings.asr_base_url.as_deref())
                .map_err(|e| RuntimeError::Message(e.to_string()))?,
        )),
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
            let client = speech_client(&base, offline)?;
            Ok(Arc::new(OpenAiCompatibleAsr::with_client(base, key, model, client)))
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
            let client = speech_client(&base, offline)?;
            Ok(Arc::new(HexServiceAsr::with_client(base, token, client).with_model(model)))
        }
        "none" => Err(
            "Speech recognition is not configured. Install Hex (auto-detected) or choose an ASR engine in Settings -> Voice."
                .into(),
        ),
        other => Err(format!("unknown ASR engine '{other}'").into()),
    }
}

fn build_tts(settings: &VoiceSettings, offline: bool) -> RuntimeResult<Arc<dyn TtsEngine>> {
    match settings.tts_engine.as_str() {
        "echo_local" => Ok(Arc::new(
            EchoLocalSpeech::new(settings.tts_base_url.as_deref())
                .map_err(|e| RuntimeError::Message(e.to_string()))?,
        )),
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
            let client = speech_client(&base, offline)?;
            Ok(Arc::new(OpenAiCompatibleTts::with_client(
                base, key, model, client,
            )))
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
        if engine == "echo_local" {
            let speech = EchoLocalSpeech::new(settings.asr_base_url.as_deref())
                .map_err(|e| RuntimeError::Message(e.to_string()))?;
            if !speech.probe().await {
                return Err(
                    "The separately installed local Echo speech server is not reachable".into(),
                );
            }
            return Ok(());
        }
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
        self.voice_start_inner(mode, language, false).await
    }

    /// The orb enables Live routing only after this explicit activation succeeds.
    pub async fn voice_start_companion(&self, language: Option<String>) -> RuntimeResult<()> {
        self.voice_start_inner(VoiceMode::HandsFree, language, true)
            .await
    }

    async fn voice_start_inner(
        &self,
        mode: VoiceMode,
        language: Option<String>,
        enable_live_commands: bool,
    ) -> RuntimeResult<()> {
        self.await_audio_ready().await?;
        let mut stop = self.emergency.subscribe();
        if self.emergency.is_triggered() {
            return Err("Unlock OpenDive before starting voice".into());
        }
        // Register the new generation before any provider discovery/probe awaits.
        // Another Start replaces it; Stop cancels it, even with no microphone open.
        let (start, generation) = self.reset_voice_capture(true).await;
        self.require_audio_enabled()?;
        let config = self.config();
        let offline = config.execution.profile == companion_protocol::ExecutionProfile::Offline;
        let mut voice_settings = config.voice.clone();
        tokio::select! {
            biased;
            _ = start.cancelled() => return Err("voice start cancelled".into()),
            _ = stop.wait_for(|active| *active) => {
                return Err("Voice startup interrupted".into());
            }
            result = self.prepare_voice_asr(&mut voice_settings) => result?,
        }
        let asr = match build_asr(&voice_settings, offline) {
            Ok(asr) => asr,
            Err(err) => {
                tracing::warn!(error = %err, "voice_start could not build an ASR engine");
                return Err(err);
            }
        };
        let wake = if config.voice.wake_word_enabled {
            Some(WakeWordMatcher::new(None))
        } else {
            None
        };
        if stop.has_changed().unwrap_or(true) || start.is_cancelled() {
            return Err("Voice startup interrupted".into());
        }
        self.require_audio_enabled()?;
        if self.voice.lock().await.generation != generation {
            return Err("voice startup was cancelled".into());
        }
        let companion_arc = self.self_arc().ok_or_else(|| {
            RuntimeError::Message("voice mode requires the runtime to be held in an Arc".into())
        })?;
        let (tx, rx) = mpsc::channel::<Vec<f32>>(64);
        let cancel = CancellationToken::new();
        let gate = Arc::new(AtomicBool::new(mode == VoiceMode::HandsFree));
        {
            // Validate and install under the same lock used by Stop. No ASR
            // stream is launched for a stale generation or an emergency.
            let mut v = self.voice.lock().await;
            self.require_audio_enabled()?;
            if start.is_cancelled()
                || stop.has_changed().unwrap_or(true)
                || v.generation != generation
            {
                return Err("voice start cancelled".into());
            }
            let capture = start_capture(
                CaptureConfig {
                    device_name: config.voice.microphone.clone(),
                    target_sample_rate: 16000,
                },
                tx,
                cancel.clone(),
            )
            .map_err(|e| RuntimeError::Message(format!("microphone error: {e}")))?;
            if self.emergency.is_triggered() || v.generation != generation {
                cancel.cancel();
                drop(v);
                let _ = tokio::task::spawn_blocking(move || capture.stop()).await;
                return Err("voice start cancelled".into());
            }
            v.asr = Some(asr.clone());
            v.mode = Some(mode);
            v.active = true;
            v.state = VoiceState::Listening;
            v.cancel = Some(cancel.clone());
            v.capture = Some(capture);
            v.gate = gate.clone();
            v.wake = wake;
            v.partial.clear();
            if enable_live_commands {
                v.live_commands = true;
            }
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
                asr,
            )
            .await;
        });
        Ok(())
    }

    /// Cancel any active or pending capture. A fresh explicit Start gets a
    /// separate token and generation; an older asynchronous provider response
    /// cannot revive it.
    async fn reset_voice_capture(&self, start_new: bool) -> (CancellationToken, u64) {
        let (handle, start, mode, generation) = {
            let mut v = self.voice.lock().await;
            v.generation = v.generation.wrapping_add(1);
            v.start_gate.cancel();
            if start_new {
                v.start_gate = CancellationToken::new();
            }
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
            (
                v.capture.take(),
                v.start_gate.clone(),
                v.mode.unwrap_or(VoiceMode::PushToTalk),
                v.generation,
            )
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
        (start, generation)
    }

    pub async fn voice_stop(&self) -> RuntimeResult<()> {
        let _ = self.reset_voice_capture(false).await;
        Ok(())
    }

    /// Route final voice transcripts to Live Mode desktop tasks instead of
    /// chat replies (used by the minimal orb companion).
    pub async fn voice_set_live_commands(&self, enabled: bool) {
        self.voice.lock().await.live_commands = enabled;
    }

    /// Stable conversation session for continuous voice interactions, so
    /// follow-up utterances ("mejor LinkedIn", "no, en verde") stay in the
    /// same DesktopInteractionSession instead of spawning a new chat each time.
    async fn voice_live_session_id(&self) -> RuntimeResult<String> {
        let ephemeral = self.config().execution.ephemeral_by_default;
        let mut voice = self.voice.lock().await;
        if let Some(id) = &voice.voice_session_id {
            let exists = if ephemeral {
                self.ephemeral_sessions
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains_key(id)
            } else {
                self.storage.session_exists(id)?
            };
            if exists {
                return Ok(id.clone());
            }
        }
        let summary = self.create_session(Some("Voice"), ephemeral, None)?;
        voice.voice_session_id = Some(summary.id.clone());
        Ok(summary.id)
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

    /// Cancel any ongoing speech playback (barge-in or emergency stop).
    pub(crate) async fn cancel_speaking(&self) {
        let mut v = self.voice.lock().await;
        if let Some(token) = v.speak_cancel.take() {
            token.cancel();
        }
        v.speaking = false;
        if v.state == VoiceState::Speaking {
            v.state = if v.active {
                VoiceState::Listening
            } else {
                VoiceState::Idle
            };
        }
    }

    /// Session-local output mute. It never enables capture or affects the
    /// emergency latch, permissions, or the user's microphone setting.
    pub async fn voice_output_muted(&self) -> bool {
        self.voice.lock().await.output_muted
    }

    pub async fn set_voice_output_muted(&self, muted: bool) {
        let changed = {
            let mut voice = self.voice.lock().await;
            let changed = voice.output_muted != muted;
            voice.output_muted = muted;
            if muted {
                if let Some(token) = voice.speak_cancel.as_ref() {
                    token.cancel();
                }
            }
            changed
        };
        if changed {
            self.events.publish_voice(VoiceEvent::OutputMuted { muted });
        }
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
            if v.output_muted || v.generation != generation {
                return Ok(());
            }
            (v.tts.clone(), v.playback.clone())
        };
        let tts = match tts {
            Some(t) => t,
            None => build_tts(
                &config.voice,
                config.execution.profile.forbids_remote_inference(),
            )?,
        };
        let token = CancellationToken::new();
        {
            let mut v = self.voice.lock().await;
            if v.output_muted || self.emergency.is_triggered() || v.generation != generation {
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
        // Another turn may own the playback state by now.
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
        if let Some(muted) = local_output_control(trimmed) {
            self.set_voice_output_muted(muted).await;
            return Ok(VoiceTurnResult::Reply {
                text: if muted {
                    "Voice output muted"
                } else {
                    "Voice output unmuted"
                }
                .into(),
            });
        }
        self.await_audio_ready().await?;
        match self
            .run_voice_chat(trimmed, &CancellationToken::new(), false)
            .await?
        {
            Some(reply) => Ok(VoiceTurnResult::Reply { text: reply }),
            None => Ok(VoiceTurnResult::Empty),
        }
    }

    async fn run_voice_chat(
        self: &Arc<Self>,
        text: &str,
        turn: &CancellationToken,
        live_only: bool,
    ) -> RuntimeResult<Option<String>> {
        let session_id = self.voice_live_session_id().await?;
        // Subscribe first. A local command can finish before start_live returns.
        let mut rx = self.events.subscribe();
        if self.emergency.is_triggered() || turn.is_cancelled() {
            return Ok(None);
        }
        let start = tokio::select! {
            biased;
            _ = turn.cancelled() => return Ok(None),
            result = self.start_live(Some(session_id.clone()), text.to_string()) => result,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        match start {
            Ok(info) => {
                let task_id = info.task.id;
                loop {
                    tokio::select! {
                        biased;
                        _ = turn.cancelled() => {
                            let _ = self.cancel_live_task(&task_id).await;
                            return Ok(None);
                        }
                        _ = tokio::time::sleep_until(deadline) => {
                            let _ = self.cancel_live_task(&task_id).await;
                            return Err("timed out waiting for desktop task".into());
                        }
                        result = rx.recv() => match result {
                            Ok(envelope) => match envelope.event {
                                CompanionEvent::TaskFinished { task_id: id, summary, .. }
                                    if id == task_id => return Ok(Some(summary)),
                                CompanionEvent::TaskStateChanged { task_id: id, state, .. }
                                    if id == task_id && matches!(state,
                                        companion_protocol::TaskState::Cancelled |
                                        companion_protocol::TaskState::Interrupted
                                    ) => return Ok(None),
                                CompanionEvent::EmergencyStop { active: true, .. } => return Ok(None),
                                _ => {}
                            },
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => {
                                let _ = self.cancel_live_task(&task_id).await;
                                return Ok(None);
                            }
                        }
                    }
                }
            }
            Err(err) if live_only || !Self::allows_chat_fallback(text) => return Err(err),
            Err(_) => {}
        }

        // A superseded chat response must never satisfy the next voice turn,
        // even when both belong to the same conversation.
        if self.emergency.is_triggered() || turn.is_cancelled() {
            return Ok(None);
        }
        let chat = turn.child_token();
        let (response, assistant_id) = self
            .send_chat_scoped(
                ChatSendRequest {
                    session_id: Some(session_id),
                    content: text.to_string(),
                    attachments: Vec::new(),
                    model: None,
                    ephemeral: self.config().execution.ephemeral_by_default,
                },
                chat.clone(),
            )
            .await?;
        loop {
            tokio::select! {
                biased;
                _ = chat.cancelled() => return Ok(None),
                _ = tokio::time::sleep_until(deadline) => {
                    chat.cancel();
                    return Err("timed out waiting for reply".into());
                }
                result = rx.recv() => match result {
                    Ok(envelope) => match envelope.event {
                        CompanionEvent::MessageCompleted { message_id, content, .. }
                            if message_id == assistant_id => return Ok(Some(content)),
                        CompanionEvent::MessageFailed { message_id, error, .. }
                            if message_id == assistant_id => return Err(error.into()),
                        CompanionEvent::GenerationCancelled { generation, .. }
                            if generation == response.generation => return Ok(None),
                        CompanionEvent::EmergencyStop { active: true, .. } => {
                            chat.cancel();
                            return Ok(None);
                        }
                        _ => {}
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => {
                        chat.cancel();
                        return Ok(None);
                    }
                }
            }
        }
    }
}

// Keep the same 300 ms tail in both the early and final decode. A
// continuation, even below the usual speech threshold, invalidates the job.
// Dropping the receiver cancels the HTTP future without blocking capture.
type LocalDecode = tokio::sync::oneshot::Receiver<companion_voice::Transcript>;

#[derive(Default)]
struct QuietTail {
    samples: usize,
    decode: Option<LocalDecode>,
}

impl QuietTail {
    const PAD: usize = 16_000 * 300 / 1000;

    fn observe(&mut self, frame: &[f32], vad: &EnergyVad, ended: bool) {
        let quiet_db = (vad.noise_floor_db() + 6.0).clamp(-68.0, -50.0);
        if (ended || vad.silence_ms() > 0)
            && companion_voice::rms(frame) <= 10.0_f32.powf(quiet_db / 20.0)
        {
            self.samples += frame.len();
        } else {
            *self = Self::default();
        }
    }

    fn audio_len(&self, len: usize) -> usize {
        len.saturating_sub(self.samples.saturating_sub(Self::PAD))
    }

    fn prepare(&mut self, asr: Arc<dyn AsrEngine>, segment: &[f32], language: &str) {
        let mut audio = segment[..self.audio_len(segment.len())].to_vec();
        companion_voice::boost_for_asr(&mut audio, 0.06, 8.0);
        let options = AsrOptions {
            language: Some(language.to_string()).filter(|s| !s.trim().is_empty()),
            partial: false,
        };
        let (mut tx, rx) = tokio::sync::oneshot::channel();
        self.decode = Some(rx);
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = tx.closed() => return,
                _ = tokio::time::sleep(Duration::from_secs(8)) => return,
                result = asr.transcribe(&audio, 16_000, &options) => result,
            };
            if let Ok(transcript) = result {
                let _ = tx.send(transcript);
            }
        });
    }

    fn finish(&mut self, segment: &mut Vec<f32>) -> Option<LocalDecode> {
        segment.truncate(self.audio_len(segment.len()));
        std::mem::take(self).decode
    }
}

async fn decode_turn(
    controller: &VoiceController,
    prepared: Option<LocalDecode>,
    segment: &[f32],
    sample_rate: u32,
    options: &AsrOptions,
    emergency: &companion_security::EmergencyStop,
) -> Result<TurnOutcome, companion_voice::VoiceError> {
    if let Some(prepared) = prepared {
        if let Ok(transcript) = prepared.await {
            return Ok(controller.classify_transcript(transcript, emergency));
        }
    }
    controller
        .transcribe_segment(segment, sample_rate, options, emergency)
        .await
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
    session_asr: Arc<dyn AsrEngine>,
) {
    let config = VadConfig {
        speech_start_ms: 80,
        hangover_ms: settings.end_silence_ms.clamp(500, 2200),
        max_speech_ms: 60_000,
        ..VadConfig::default()
    };
    let mut vad = EnergyVad::new(config);
    // Keep 320 ms of mono PCM, including the frames used to confirm onset.
    const PRE_ROLL: usize = 16_000 * 320 / 1000;
    let mut lead = std::collections::VecDeque::with_capacity(PRE_ROLL);
    let mut partial: Option<tokio::task::JoinHandle<()>> = None;
    let mut tail = QuietTail::default();
    let mut next_preview = 0;
    let mut overflow = false;
    let preview_interval = settings.partial_interval_ms.clamp(1000, 5000) as usize * 16;
    // Bind speculative audio to the engine configured for this exact
    // capture session, even if the user restarts voice with a new endpoint.
    let preview_asr =
        (settings.asr_engine == "hex" && settings.asr_base_url.is_none()).then_some(session_asr);
    let mut segment: Vec<f32> = Vec::new();
    let mut speech_active = false;
    let mut level_counter: u32 = 0;
    // Cancellation token of the turn currently being transcribed/answered.
    // A new user utterance cancels it so continuous mode stays interruptible.
    let mut current_turn: Option<CancellationToken> = None;
    let mut question_at_onset: Option<String> = None;

    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            frame = rx.recv() => {
                let Some(packet) = frame else { break };
                level_counter += 1;
                if level_counter >= 2 {
                    level_counter = 0;
                    let level = companion_voice::rms(&packet);
                    events.publish_voice(VoiceEvent::AudioLevel { rms: level, peak: level.min(1.0) });
                }
                if !gate.load(Ordering::SeqCst) {
                    lead.clear();
                    vad = EnergyVad::new(config);
                    overflow = false;
                    if let Some(job) = partial.take() { job.abort(); }
                    if speech_active {
                        speech_active = false;
                        let prepared = tail.finish(&mut segment);
                        let finished = std::mem::take(&mut segment);
                        if finished.len() >= 1600 {
                            if let Some(companion) = &companion {
                                spawn_voice_segment(companion, &events, &emergency, &settings, finished, 16000, &cancel, &mut current_turn, question_at_onset.take(), prepared);
                            }
                        }
                    }
                    continue;
                }
                // Driver callbacks are not a speech clock. Analyze at most
                // 10 ms at once so one pop in a large packet cannot count
                // as an entire voice onset or obscure a pause.
                for frame in packet.chunks(160) {
                    if cancel.is_cancelled() { break; }
                    if !speech_active && !overflow {
                        lead.extend(frame.iter().copied());
                        lead.drain(..lead.len().saturating_sub(PRE_ROLL));
                    }
                    let frame_events = vad.push_frame(frame);
                    let mut started = false;
                    let mut ended = false;
                    for ev in frame_events {
                        match ev {
                            VadEvent::SpeechStart => started = true,
                            VadEvent::SpeechEnd { .. } => ended = true,
                        }
                    }
                    // SpeechEnd + SpeechStart in one frame is the VAD length
                    // limit. Never dispatch a clipped command or its trailing half.
                    if (started && ended) || segment.len() > 16_000 * 90 {
                        if let Some(job) = partial.take() { job.abort(); }
                        tail = QuietTail::default();
                        overflow = true;
                        speech_active = false;
                        segment.clear();
                        events.publish_voice(VoiceEvent::Error {
                            message: "Voice command too long. Please repeat a shorter command.".into(),
                        });
                    }
                    if overflow {
                        if ended && !started {
                            overflow = false;
                            events.publish_voice(VoiceEvent::StateChanged { state: VoiceState::Listening, mode });
                        }
                        continue;
                    }
                    if started {
                        speech_active = true;
                        segment.clear();
                        segment.extend(lead.drain(..));
                        next_preview = segment.len() + 16_000 * 550 / 1000;
                        // The user started speaking: take control immediately.
                        // Cancel any previous voice turn and, if the assistant is
                        // thinking/transcribing/speaking, cancel it (barge-in) and
                        // steer to the new utterance. Capture keeps running so the
                        // always-listening mode never blocks on a reply.
                        question_at_onset = companion.as_ref().and_then(|owner| owner.pending_question_id());
                        if question_at_onset.is_none() {
                            if let Some(turn) = current_turn.take() {
                                turn.cancel();
                            }
                        }
                        if let Some(companion) = &companion {
                            let (was_speaking, was_thinking, state_owner, mode_current) = {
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
                                let state_owner = v.active;
                                let mode_current = v.mode.unwrap_or(mode);
                                (was_speaking, was_thinking, state_owner, mode_current)
                            };
                            if was_speaking || (was_thinking && question_at_onset.is_none()) {
                                events.publish_voice(VoiceEvent::SpeechInterrupted {
                                    reason: if was_speaking {
                                        "barge-in: user started speaking".into()
                                    } else {
                                        "interrupted by user speech".into()
                                    },
                                });
                            }
                            if state_owner {
                                events.publish_voice(VoiceEvent::StateChanged {
                                    state: VoiceState::Capturing,
                                    mode: mode_current,
                                });
                            }
                        }
                        events.publish_voice(VoiceEvent::SpeechStarted);
                    } else if speech_active {
                        segment.extend_from_slice(frame);
                    }
                    if let Some(asr) = preview_asr.as_ref().filter(|_| speech_active) {
                        tail.observe(frame, &vad, ended);
                        // Never queue a second decode behind an unfinished preview.
                        // A long or noisy utterance still uses the normal final path.
                        if !ended && tail.samples >= QuietTail::PAD && tail.decode.is_none()
                            && segment.len() <= 16_000 * 12
                            && partial.as_ref().is_none_or(|job| job.is_finished())
                        {
                            tail.prepare(asr.clone(), &segment, &settings.language);
                        }
                    }
                    // Preview on the local service while speaking. Never queue
                    // partials behind a slow decoder or execute an interim command.
                    if speech_active && !ended && segment.len() >= next_preview
                        && segment.len() <= 16_000 * 12 && vad.silence_ms() < 150
                        && partial.as_ref().is_none_or(|job| job.is_finished())
                    {
                        if let Some(asr) = preview_asr.clone() {
                            next_preview = segment.len() + preview_interval;
                            let audio = segment.clone();
                            let bus = events.clone();
                            let stop = emergency.clone();
                            let cancelled = cancel.clone();
                            let opts = AsrOptions { language: Some(settings.language.clone()), partial: true };
                            partial = Some(tokio::spawn(async move {
                                let start = std::time::Instant::now();
                                if let Ok(result) = asr.transcribe(&audio, 16000, &opts).await {
                                    if cancelled.is_cancelled() { return; }
                                    let text = result.text.trim();
                                    if let Some(phrase) = match_emergency(text) {
                                        stop.trigger(format!("voice: {phrase}"));
                                        bus.publish_voice(VoiceEvent::EmergencyCommand {
                                            phrase: phrase.into(), raw_text: text.into(),
                                        });
                                    } else if !text.is_empty() {
                                        bus.publish_voice(VoiceEvent::PartialTranscript {
                                            text: text.into(), latency_ms: start.elapsed().as_millis() as u64,
                                        });
                                    }
                                }
                            }));
                        }
                    }
                    if ended && speech_active {
                        if let Some(job) = partial.take() { job.abort(); }
                        // Keep a short tail for unvoiced consonants, not the
                        // entire end-of-turn wait, in the final ASR request.
                        let prepared = if preview_asr.is_some() {
                            tail.finish(&mut segment)
                        } else {
                            let trim = config.hangover_ms.saturating_sub(300) as usize * 16;
                            segment.truncate(segment.len().saturating_sub(trim));
                            None
                        };
                        speech_active = false;
                        let finished = std::mem::take(&mut segment);
                        if finished.len() >= 1600 {
                            events.publish_voice(VoiceEvent::EndOfTurn);
                            if let Some(companion) = &companion {
                                spawn_voice_segment(companion, &events, &emergency, &settings, finished, 16000, &cancel, &mut current_turn, question_at_onset.take(), prepared);
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(job) = partial {
        job.abort();
    }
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
    question_id: Option<String>,
    prepared: Option<LocalDecode>,
) {
    if let Some(id) = question_id {
        // This is a reply to the existing task. Never reclassify late audio
        // as a new desktop command or as the answer to a later question.
        let owner = companion.clone();
        let language = settings.language.clone();
        let cancel = cancel.clone();
        let mut segment = segment;
        companion_voice::boost_for_asr(&mut segment, 0.06, 8.0);
        tokio::spawn(async move {
            let asr = {
                let mut voice = owner.voice.lock().await;
                if cancel.is_cancelled() || !voice.active {
                    return;
                }
                voice.state = VoiceState::Listening;
                owner.events.publish_voice(VoiceEvent::StateChanged {
                    state: voice.state,
                    mode: voice.mode.unwrap_or(VoiceMode::HandsFree),
                });
                voice.asr.clone()
            };
            if owner.pending_question_id().as_ref() != Some(&id) {
                return;
            }
            let Some(asr) = asr else { return };
            let options = AsrOptions {
                language: Some(language),
                partial: false,
            };
            let controller = VoiceController::new(asr, None);
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                res = decode_turn(&controller, prepared, &segment, sample_rate, &options, &owner.emergency) => res,
            };
            if cancel.is_cancelled() {
                return;
            }
            match result {
                Ok(TurnOutcome::UserUtterance { text, .. }) if !owner.emergency.is_triggered() => {
                    let _ = owner.answer_question_by_id(&id, text);
                }
                Ok(TurnOutcome::Emergency { phrase, raw_text }) => {
                    owner
                        .events
                        .publish_voice(VoiceEvent::EmergencyCommand { phrase, raw_text });
                }
                Err(err) => owner.events.publish_voice(VoiceEvent::Error {
                    message: err.to_string(),
                }),
                _ => {}
            }
        });
        return;
    }
    let turn_cancel = cancel.child_token();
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
            prepared,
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
    mut segment: Vec<f32>,
    sample_rate: u32,
    cancel: &CancellationToken,
    turn_cancel: &CancellationToken,
    prepared: Option<LocalDecode>,
) {
    // VAD works on the raw signal; once a segment is accepted, lift quiet
    // speech so local/remote recognizers hear it as clearly as a loud take.
    companion_voice::boost_for_asr(&mut segment, 0.06, 8.0);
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
        partial: false,
    };
    // Capture has ended. Decode once, without replaying every 100 ms
    // chunk through the batch recognizer as a sequence of prefixes.
    let controller = VoiceController::new(asr, None);
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => return,
        _ = turn_cancel.cancelled() => return,
        result = decode_turn(&controller, prepared, &segment, sample_rate, &options, emergency) => result,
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
            {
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
            }
            // Wake-word gating when enabled (the streaming path bypasses the
            // controller's wake filter, so apply it here as well).
            let gated = {
                let v = companion.voice.lock().await;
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
                if let Some(muted) = local_output_control(&utterance) {
                    companion.set_voice_output_muted(muted).await;
                    let mut voice = companion.voice.lock().await;
                    if voice.active && !voice.speaking && !stale() {
                        voice.state = VoiceState::Listening;
                        let mode = voice.mode.unwrap_or(VoiceMode::PushToTalk);
                        events.publish_voice(VoiceEvent::StateChanged {
                            state: VoiceState::Listening,
                            mode,
                        });
                    }
                    return;
                }
                let live_only = companion.voice.lock().await.live_commands;
                if stale() {
                    return;
                }
                let reply = companion
                    .run_voice_chat(&utterance, turn_cancel, live_only)
                    .await;
                if !turn_cancel.is_cancelled()
                    && !cancel.is_cancelled()
                    && !emergency.is_triggered()
                {
                    if let Err(err) = reply {
                        events.publish_voice(VoiceEvent::Error {
                            message: err.to_string(),
                        });
                    }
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

    #[test]
    fn output_controls_match_only_complete_utterances() {
        assert_eq!(local_output_control("¡Cállate!"), Some(true));
        assert_eq!(local_output_control("UNMUTE"), Some(false));
        assert_eq!(local_output_control("tell him to be quiet"), None);
        assert_eq!(local_output_control("show yourself"), None);
        assert_eq!(local_output_control("stop listening"), None);
    }

    #[tokio::test]
    async fn mute_commands_do_not_start_capture_or_require_a_model() {
        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        companion
            .process_voice_transcript("be quiet")
            .await
            .unwrap();
        assert!(companion.voice_output_muted().await);
        assert!(!companion.voice.lock().await.active);
        // No TTS engine is required and muted speech is a no-op.
        companion.speak_text("do not play".into()).await.unwrap();
        companion.process_voice_transcript("unmute").await.unwrap();
        assert!(!companion.voice_output_muted().await);
        assert!(!companion.voice.lock().await.active);
    }

    #[tokio::test]
    async fn stop_cancels_pending_asr_probe_and_a_new_start_has_its_own_generation() {
        use axum::{routing::get, Router};
        use tokio::sync::Notify;

        let dir = tempfile::tempdir().unwrap();
        let companion = Companion::open_with_backend(
            Some(dir.path().to_path_buf()),
            Some(Arc::new(MockPlatform::new())),
        )
        .unwrap();
        let arrived = Arc::new(Notify::new());
        let host = {
            let arrived = arrived.clone();
            Router::new().route(
                "/",
                get(move || {
                    let arrived = arrived.clone();
                    async move {
                        arrived.notify_one();
                        std::future::pending::<()>().await;
                        "ok"
                    }
                }),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        {
            let mut config = companion.config.write().unwrap();
            config.voice.asr_engine = "echo_local".into();
            config.voice.asr_base_url = Some(format!("http://{}", listener.local_addr().unwrap()));
        }
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, host).await;
        });
        for _ in 0..2 {
            let runtime = companion.clone();
            let pending = tokio::spawn(async move { runtime.voice_start_companion(None).await });
            tokio::time::timeout(Duration::from_secs(2), arrived.notified())
                .await
                .expect("fresh explicit start should reach the local ASR probe");
            companion.voice_stop().await.unwrap();
            let result = tokio::time::timeout(Duration::from_secs(1), pending)
                .await
                .expect("Stop must not wait for the provider")
                .unwrap();
            assert!(result.unwrap_err().to_string().contains("cancelled"));
            let voice = companion.voice.lock().await;
            assert!(!voice.active);
            assert!(voice.capture.is_none());
            assert!(!voice.live_commands);
        }
        server.abort();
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
                None,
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
            None,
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
