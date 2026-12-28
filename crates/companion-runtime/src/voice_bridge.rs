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
    PlaybackOutcome, StreamingTranscriber, TtsEngine, TurnOutcome, VadConfig, VadEvent,
    VoiceController, WakeWordMatcher, WhisperCliAsr, WindowsSapiTts,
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDevices {
    pub inputs: Vec<VoiceDevice>,
    pub outputs: Vec<VoiceDevice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VoiceTurnResult {
    Emergency { phrase: String },
    Reply { text: String },
    Empty,
}

pub(crate) struct VoiceRuntime {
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
        // Register the new generation before any provider discovery/probe awaits.
        // Another Start replaces it; Stop cancels it, even with no microphone open.
        let start = self.reset_voice_capture(true).await;
        let config = self.config();
        let offline = config.execution.profile == companion_protocol::ExecutionProfile::Offline;
        let mut voice_settings = config.voice.clone();
        tokio::select! {
            biased;
            _ = start.cancelled() => return Err("voice start cancelled".into()),
            result = self.prepare_voice_asr(&mut voice_settings) => result?,
        }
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
            if start.is_cancelled() || self.emergency.is_triggered() {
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
            if self.emergency.is_triggered() {
                cancel.cancel();
                drop(v);
                let _ = tokio::task::spawn_blocking(move || capture.stop()).await;
                return Err("voice start cancelled".into());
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
            )
            .await;
        });
        Ok(())
    }

    /// Cancel any active or pending capture. A fresh explicit Start gets a
    /// separate token; an older asynchronous provider response cannot revive it.
    async fn reset_voice_capture(&self, start_new: bool) -> CancellationToken {
        let (handle, start) = {
            let mut v = self.voice.lock().await;
            v.start_gate.cancel();
            if start_new {
                v.start_gate = CancellationToken::new();
            }
            v.active = false;
            if let Some(cancel) = v.cancel.take() {
                cancel.cancel();
            }
            if let Some(speak) = v.speak_cancel.take() {
                speak.cancel();
            }
            v.speaking = false;
            v.gate.store(false, Ordering::SeqCst);
            v.state = VoiceState::Idle;
            // Publish under the lock so an older asynchronous Stop cannot
            // announce Idle after a newer Start has installed Listening.
            self.events.publish_voice(VoiceEvent::StateChanged {
                state: VoiceState::Idle,
                mode: v.mode.unwrap_or(VoiceMode::PushToTalk),
            });
            (v.capture.take(), v.start_gate.clone())
        };
        if let Some(handle) = handle {
            let _ = tokio::task::spawn_blocking(move || handle.stop()).await;
        }
        start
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

    pub fn voice_devices(&self) -> VoiceDevices {
        let inputs = companion_voice::list_input_devices()
            .map(|list| {
                list.into_iter()
                    .map(|d| VoiceDevice {
                        id: d.name.clone(),
                        name: d.name,
                        is_default: d.is_default,
                    })
                    .collect()
            })
            .unwrap_or_default();
        VoiceDevices {
            inputs,
            outputs: Vec::new(),
        }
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
        let token = {
            let mut v = self.voice.lock().await;
            let t = v.speak_cancel.take();
            if v.speaking {
                v.speaking = false;
            }
            t
        };
        if let Some(token) = token {
            token.cancel();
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
        let trimmed: String = text.trim().chars().take(1500).collect();
        if trimmed.is_empty() {
            return Ok(());
        }
        let config = self.config();
        let tts = {
            let v = self.voice.lock().await;
            if v.output_muted {
                return Ok(());
            }
            v.tts.clone()
        };
        let tts = match tts {
            Some(t) => t,
            None => build_tts(&config.voice)?,
        };
        let playback = {
            let v = self.voice.lock().await;
            v.playback.clone()
        };
        self.cancel_speaking().await;
        let token = CancellationToken::new();
        {
            let mut v = self.voice.lock().await;
            if v.output_muted {
                return Ok(());
            }
            v.speak_cancel = Some(token.clone());
            v.speaking = true;
            v.state = VoiceState::Speaking;
        }
        self.events.publish_voice(VoiceEvent::SpeakingStarted {
            text: trimmed.clone(),
        });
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
        {
            let mut v = self.voice.lock().await;
            v.speaking = false;
            v.speak_cancel = None;
            if v.active {
                v.state = VoiceState::Listening;
            } else {
                v.state = VoiceState::Idle;
            }
        }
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
        let active = { self.voice.lock().await.active };
        if !active {
            return;
        }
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
            let _ = this.speak_text(content).await;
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
                        let (was_speaking, was_thinking, speaking_token) = {
                            let mut v = companion.voice.lock().await;
                            let was_speaking = v.speaking;
                            let was_thinking = matches!(v.state, VoiceState::Transcribing | VoiceState::Thinking);
                            v.state = VoiceState::Capturing;
                            let token = if v.speaking { v.speak_cancel.take() } else { None };
                            (was_speaking, was_thinking, token)
                        };
                        if let Some(token) = speaking_token {
                            token.cancel();
                        }
                        if was_thinking {
                            // A new spoken instruction supersedes the in-flight reply.
                            companion.cancel_all_chat_generations().await;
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
    if cancel.is_cancelled() || turn_cancel.is_cancelled() {
        return;
    }
    let asr = { companion.voice.lock().await.asr.clone() };
    let Some(asr) = asr else {
        events.publish_voice(VoiceEvent::Error {
            message: "no ASR engine configured".into(),
        });
        return;
    };
    {
        let mut v = companion.voice.lock().await;
        v.state = VoiceState::Transcribing;
        v.partial.clear();
    }
    let options = AsrOptions {
        language: Some(settings.language.clone()).filter(|s| !s.trim().is_empty()),
        partial: true,
    };
    let chunk_size = (sample_rate as usize / 10).max(160); // 100 ms chunks for partials
    let chunks: Vec<Vec<f32>> = segment.chunks(chunk_size).map(|c| c.to_vec()).collect();
    let chunk_count = chunks.len();

    // Use the controller for a clean single-shot path when there is only one
    // chunk, otherwise stream partials through the transcriber.
    let outcome = if chunk_count <= 1 || cancel.is_cancelled() {
        let controller = VoiceController::new(asr.clone(), None);
        controller
            .transcribe_segment(&segment, sample_rate, &options, emergency)
            .await
    } else {
        let transcriber =
            StreamingTranscriber::new(asr.clone(), settings.partial_interval_ms.max(100));
        let events_partial = events.clone();
        transcriber
            .transcribe_streaming(
                chunks,
                sample_rate,
                &options,
                move |partial| {
                    events_partial.publish_voice(VoiceEvent::PartialTranscript {
                        text: partial.to_string(),
                        latency_ms: 0,
                    });
                },
                emergency,
            )
            .await
    };

    if cancel.is_cancelled() || turn_cancel.is_cancelled() {
        // A newer utterance (or stop) superseded this turn while transcribing.
        return;
    }
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(err) => {
            events.publish_voice(VoiceEvent::Error {
                message: err.to_string(),
            });
            let mut v = companion.voice.lock().await;
            if v.active {
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                drop(v);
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
            if v.active {
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                drop(v);
                events.publish_voice(VoiceEvent::StateChanged {
                    state: VoiceState::Listening,
                    mode,
                });
            }
        }
        TurnOutcome::UserUtterance { text, language } => {
            if cancel.is_cancelled() || turn_cancel.is_cancelled() {
                return;
            }
            events.publish_voice(VoiceEvent::FinalTranscript {
                text: text.clone(),
                language,
            });
            {
                let mut v = companion.voice.lock().await;
                v.last_transcript = text.clone();
                v.partial.clear();
                if v.active {
                    v.state = VoiceState::Thinking;
                }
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
                    if voice.active && !voice.speaking {
                        voice.state = VoiceState::Listening;
                        let mode = voice.mode.unwrap_or(VoiceMode::PushToTalk);
                        drop(voice);
                        events.publish_voice(VoiceEvent::StateChanged {
                            state: VoiceState::Listening,
                            mode,
                        });
                    }
                    return;
                }
                // A newer spoken instruction supersedes any still-running work.
                companion.cancel_all_chat_generations().await;
                let live_commands = companion.voice.lock().await.live_commands;
                if live_commands {
                    // Minimal companion mode: talk to the desktop, not a chat,
                    // preserving the same interaction session across utterances.
                    let _ = companion.cancel_live().await;
                    let session_id = companion.voice_live_session_id().await;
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
            if v.active && !v.speaking {
                v.state = VoiceState::Listening;
                let mode = v.mode.unwrap_or(VoiceMode::PushToTalk);
                drop(v);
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
