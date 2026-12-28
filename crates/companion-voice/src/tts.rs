//! Text-to-speech engines.
//!
//! [`TtsEngine`] adapters produce an [`AudioClip`] (mono `f32` samples) from
//! text. Available engines:
//!
//! - [`MockTts`] — deterministic test double: records every text and returns
//!   a 440 Hz tone whose duration grows with the text length.
//! - [`OpenAiCompatibleTts`] — `POST {base}/audio/speech` against
//!   whisper-style local servers, speaches, or OpenAI. The reply WAV is
//!   decoded to mono samples.
//! - [`WindowsSapiTts`] — **experimental**: drives the Windows SAPI
//!   synthesizer through PowerShell. Text travels through a temporary UTF-8
//!   file (never interpolated into the script), so quotes and shell
//!   metacharacters in the text cannot inject commands.
//! - [`MacSayTts`], [`EspeakTts`], [`PiperTts`] — command-line adapters.
//!   They compile everywhere and return [`VoiceError::Unsupported`] at
//!   runtime when the platform or binary is unavailable.

#[cfg(target_os = "windows")]
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use companion_protocol::TtsOptions;
use serde_json::json;

use crate::pcm::decode_wav;
use crate::{find_in_path, truncate_for_error, VoiceError};

/// Synthesised speech as mono samples at a declared rate.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioClip {
    pub pcm: Vec<f32>,
    pub sample_rate: u32,
}

impl AudioClip {
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            0
        } else {
            self.pcm.len() as u64 * 1000 / self.sample_rate as u64
        }
    }
}

/// Text-to-speech engine.
#[async_trait]
pub trait TtsEngine: Send + Sync {
    fn name(&self) -> &str;
    async fn synthesize(&self, text: &str, options: &TtsOptions) -> Result<AudioClip, VoiceError>;
}

/// Metadata about a command-line TTS adapter's availability. Used by the
/// `CommandTts` family so settings code can explain what is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTtsInfo {
    pub name: String,
    pub binary: Option<std::path::PathBuf>,
    pub platform_supported: bool,
}

impl AudioClip {
    fn tone(sample_rate: u32, duration_ms: u64, freq_hz: f32, amplitude: f32) -> Self {
        let n = (sample_rate as u64 * duration_ms / 1000) as usize;
        let pcm = (0..n)
            .map(|i| {
                (2.0 * std::f32::consts::PI * freq_hz * i as f32 / sample_rate as f32).sin()
                    * amplitude
            })
            .collect();
        Self { pcm, sample_rate }
    }
}

/// Deterministic test double. Records every synthesised text and returns a
/// 440 Hz tone lasting 20 ms per input byte at 22050 Hz.
#[derive(Debug, Clone, Default)]
pub struct MockTts {
    texts: Arc<Mutex<Vec<String>>>,
}

impl MockTts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn recorded_texts(&self) -> Vec<String> {
        self.texts.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.texts.lock() {
            g.clear();
        }
    }
}

#[async_trait]
impl TtsEngine for MockTts {
    fn name(&self) -> &str {
        "mock-tts"
    }

    async fn synthesize(&self, text: &str, _options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        self.texts
            .lock()
            .map_err(|_| VoiceError::Provider("mock TTS lock poisoned".to_string()))?
            .push(text.to_string());
        let duration_ms = text.len() as u64 * 20;
        Ok(AudioClip::tone(22050, duration_ms, 440.0, 0.3))
    }
}

/// TTS client for OpenAI-compatible speech servers.
pub struct OpenAiCompatibleTts {
    base_url: String,
    api_key: Option<String>,
    model: String,
    client: reqwest::Client,
}

impl OpenAiCompatibleTts {
    pub fn new(base_url: String, api_key: Option<String>, model: String) -> Self {
        Self::with_client(base_url, api_key, model, reqwest::Client::new())
    }

    pub fn with_client(
        base_url: String,
        api_key: Option<String>,
        model: String,
        client: reqwest::Client,
    ) -> Self {
        Self {
            base_url: crate::asr::ensure_v1_base(&base_url),
            api_key,
            model,
            client,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

#[async_trait]
impl TtsEngine for OpenAiCompatibleTts {
    fn name(&self) -> &str {
        "openai-compatible-tts"
    }

    async fn synthesize(&self, text: &str, options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        let speed = if options.rate > 0.0 {
            options.rate
        } else {
            1.0
        };
        let payload = json!({
            "model": self.model,
            "input": text,
            "voice": options.voice.clone().unwrap_or_else(|| "alloy".to_string()),
            "response_format": "wav",
            "speed": speed,
        });
        let url = format!("{}/audio/speech", self.base_url);
        let mut request = self.client.post(&url).json(&payload);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|e| VoiceError::Provider(format!("POST {url} failed: {e}")))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| VoiceError::Provider(format!("reading TTS response failed: {e}")))?;
        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes);
            return Err(VoiceError::Provider(format!(
                "TTS provider returned HTTP {status}: {}",
                truncate_for_error(&body)
            )));
        }
        let (pcm, sample_rate) = decode_wav(&bytes).map_err(|e| {
            VoiceError::Provider(format!("TTS provider returned undecodable audio: {e}"))
        })?;
        Ok(AudioClip { pcm, sample_rate })
    }
}

/// Map a rate multiplier (1.0 = normal) onto the SAPI integer rate range
/// −5..=5, clamped.
pub(crate) fn sapi_rate(rate: f32) -> i32 {
    (((rate - 1.0) * 5.0).round() as i32).clamp(-5, 5)
}

/// Escape a string for a PowerShell single-quoted literal (double the
/// quotes). Used for file paths and the voice name, never for user text.
fn ps_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Windows SAPI text-to-speech via PowerShell. **Experimental**: it depends
/// on `System.Speech` being installed and on PowerShell being on `PATH`;
/// failures surface as [`VoiceError::Unsupported`] (missing tooling) or
/// [`VoiceError::Provider`] (synthesis failed).
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsSapiTts;

impl WindowsSapiTts {
    pub fn new() -> Self {
        Self
    }

    /// True on Windows when PowerShell is discoverable.
    pub fn available() -> bool {
        cfg!(windows)
            && (find_in_path("powershell.exe").is_some() || find_in_path("powershell").is_some())
    }

    /// Build the PowerShell script. `text_path` must contain the UTF-8 text;
    /// the script reads it with `Get-Content -Raw -Encoding UTF8`, so the
    /// spoken text itself never appears in (and cannot inject into) the
    /// script. Kept side-effect free so it is unit-testable off Windows.
    pub fn build_script(
        text_path: &Path,
        wav_path: &Path,
        rate: f32,
        voice: Option<&str>,
    ) -> String {
        let mut script = String::new();
        script.push_str("Add-Type -AssemblyName System.Speech\n");
        script.push_str("$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer\n");
        if let Some(voice) = voice {
            script.push_str(&format!(
                "$synth.SelectVoice({})\n",
                ps_single_quoted(voice)
            ));
        }
        script.push_str(&format!("$synth.Rate = {}\n", sapi_rate(rate)));
        script.push_str("$synth.Volume = 100\n");
        script.push_str(&format!(
            "$text = Get-Content -LiteralPath {} -Raw -Encoding UTF8\n",
            ps_single_quoted(&text_path.to_string_lossy())
        ));
        script.push_str(&format!(
            "try {{ $synth.SetOutputToWaveFile({}); $synth.Speak($text) }} finally {{ $synth.Dispose() }}\n",
            ps_single_quoted(&wav_path.to_string_lossy())
        ));
        script
    }
}

#[async_trait]
impl TtsEngine for WindowsSapiTts {
    fn name(&self) -> &str {
        "windows-sapi-tts"
    }

    async fn synthesize(&self, text: &str, options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        #[cfg(windows)]
        {
            if !Self::available() {
                return Err(VoiceError::Unsupported(
                    "Windows SAPI TTS requires PowerShell on PATH".to_string(),
                ));
            }
            let dir = tempfile::tempdir()
                .map_err(|e| VoiceError::Provider(format!("temp dir failed: {e}")))?;
            let text_path = dir.path().join("text.txt");
            let wav_path = dir.path().join("speech.wav");
            {
                let mut file = std::fs::File::create(&text_path).map_err(VoiceError::Io)?;
                file.write_all(text.as_bytes()).map_err(VoiceError::Io)?;
            }
            let script = Self::build_script(
                &text_path,
                &wav_path,
                options.rate,
                options.voice.as_deref(),
            );
            let program = find_in_path("powershell.exe")
                .or_else(|| find_in_path("powershell"))
                .unwrap_or_else(|| std::path::PathBuf::from("powershell.exe"));
            let run = async {
                tokio::process::Command::new(&program)
                    .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                    .kill_on_drop(true)
                    .output()
                    .await
            };
            let output = tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .map_err(|_| {
                    VoiceError::Provider("Windows SAPI TTS timed out after 30s".to_string())
                })?
                .map_err(|e| VoiceError::Provider(format!("failed to run PowerShell: {e}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(VoiceError::Provider(format!(
                    "Windows SAPI TTS failed ({}): {}",
                    output.status,
                    truncate_for_error(stderr.trim())
                )));
            }
            let bytes = std::fs::read(&wav_path).map_err(VoiceError::Io)?;
            let (pcm, sample_rate) = decode_wav(&bytes)?;
            Ok(AudioClip { pcm, sample_rate })
        }
        #[cfg(not(windows))]
        {
            let _ = (text, options);
            Err(VoiceError::Unsupported(
                "Windows SAPI TTS is only available on Windows".to_string(),
            ))
        }
    }
}

/// Run a command to completion with optional stdin and a timeout, mapping a
/// missing binary to [`VoiceError::Unsupported`] and other failures to
/// [`VoiceError::Provider`].
async fn run_command(
    program: &str,
    args: &[String],
    stdin_data: Option<&[u8]>,
    timeout: Duration,
) -> Result<std::process::Output, VoiceError> {
    use tokio::io::AsyncWriteExt;
    let run = async {
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .kill_on_drop(true)
            .stdin(if stdin_data.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    VoiceError::Unsupported(format!("{program} not found on PATH"))
                } else {
                    VoiceError::Provider(format!("failed to run {program}: {e}"))
                }
            })?;
        if let Some(data) = stdin_data {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(data).await;
                let _ = stdin.shutdown().await;
            }
        }
        child
            .wait_with_output()
            .await
            .map_err(|e| VoiceError::Provider(format!("{program} failed: {e}")))
    };
    tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| VoiceError::Provider(format!("{program} timed out")))?
}

/// Read and decode a WAV file a command-line engine produced.
fn read_clip(path: &Path) -> Result<AudioClip, VoiceError> {
    let bytes = std::fs::read(path).map_err(VoiceError::Io)?;
    let (pcm, sample_rate) = decode_wav(&bytes)?;
    Ok(AudioClip { pcm, sample_rate })
}

/// Map a rate multiplier onto words-per-minute for `say`/`espeak-ng`
/// (their native unit), with `base_wpm` as the 1.0× reference.
pub(crate) fn wpm_for_rate(base_wpm: u32, rate: f32) -> u32 {
    let clamped = if rate > 0.0 { rate } else { 1.0 };
    (base_wpm as f32 * clamped).round().max(1.0) as u32
}

/// macOS `say` adapter. Real synthesis runs only on macOS; elsewhere the
/// adapter reports its platform as unsupported (the argument builder still
/// works everywhere for testing).
#[derive(Debug, Clone, Default)]
pub struct MacSayTts {
    pub voice: Option<String>,
    /// Words per minute; overrides conversion from [`TtsOptions::rate`].
    pub words_per_minute: Option<u32>,
}

impl MacSayTts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_voice_rate(voice: Option<String>, words_per_minute: Option<u32>) -> Self {
        Self {
            voice,
            words_per_minute,
        }
    }

    pub fn is_supported_platform() -> bool {
        cfg!(target_os = "macos")
    }

    pub fn info(&self) -> CommandTtsInfo {
        CommandTtsInfo {
            name: "mac-say-tts".to_string(),
            binary: find_in_path("say"),
            platform_supported: Self::is_supported_platform(),
        }
    }

    /// `say -v {voice} -r {wpm} -o {out} --data-format=LEI16@22050 --file {text}`
    pub fn build_args(
        &self,
        text_path: &Path,
        out_path: &Path,
        options: &TtsOptions,
    ) -> Vec<String> {
        let mut args = Vec::new();
        let voice = self.voice.clone().or_else(|| options.voice.clone());
        if let Some(voice) = voice {
            args.push("-v".to_string());
            args.push(voice);
        }
        let wpm = self
            .words_per_minute
            .unwrap_or_else(|| wpm_for_rate(175, options.rate));
        args.push("-r".to_string());
        args.push(wpm.to_string());
        args.push("-o".to_string());
        args.push(out_path.to_string_lossy().into_owned());
        args.push("--data-format=LEI16@22050".to_string());
        args.push("--file".to_string());
        args.push(text_path.to_string_lossy().into_owned());
        args
    }
}

#[async_trait]
impl TtsEngine for MacSayTts {
    fn name(&self) -> &str {
        "mac-say-tts"
    }

    async fn synthesize(&self, text: &str, options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        if !Self::is_supported_platform() {
            return Err(VoiceError::Unsupported(
                "MacSayTts is only supported on macOS".to_string(),
            ));
        }
        let dir = tempfile::tempdir()
            .map_err(|e| VoiceError::Provider(format!("temp dir failed: {e}")))?;
        let text_path = dir.path().join("text.txt");
        let wav_path = dir.path().join("speech.wav");
        std::fs::write(&text_path, text).map_err(VoiceError::Io)?;
        let args = self.build_args(&text_path, &wav_path, options);
        let output = run_command("say", &args, None, Duration::from_secs(30)).await?;
        if !output.status.success() {
            return Err(VoiceError::Provider(format!(
                "say exited with {}: {}",
                output.status,
                truncate_for_error(String::from_utf8_lossy(&output.stderr).trim())
            )));
        }
        read_clip(&wav_path)
    }
}

/// `espeak-ng` adapter (falls back to `espeak`). Text goes through stdin.
#[derive(Debug, Clone, Default)]
pub struct EspeakTts {
    pub voice: Option<String>,
    pub words_per_minute: Option<u32>,
}

impl EspeakTts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn binary(&self) -> Option<std::path::PathBuf> {
        find_in_path("espeak-ng").or_else(|| find_in_path("espeak"))
    }

    pub fn is_supported_platform() -> bool {
        true
    }

    pub fn info(&self) -> CommandTtsInfo {
        CommandTtsInfo {
            name: "espeak-tts".to_string(),
            binary: self.binary(),
            platform_supported: Self::is_supported_platform(),
        }
    }

    /// `espeak-ng -w {out} -s {wpm} -v {voice} --stdin`
    pub fn build_args(&self, out_path: &Path, options: &TtsOptions) -> Vec<String> {
        let mut args = vec!["-w".to_string(), out_path.to_string_lossy().into_owned()];
        let wpm = self
            .words_per_minute
            .unwrap_or_else(|| wpm_for_rate(175, options.rate));
        args.push("-s".to_string());
        args.push(wpm.to_string());
        if let Some(voice) = self.voice.clone().or_else(|| options.voice.clone()) {
            args.push("-v".to_string());
            args.push(voice);
        }
        args.push("--stdin".to_string());
        args
    }
}

#[async_trait]
impl TtsEngine for EspeakTts {
    fn name(&self) -> &str {
        "espeak-tts"
    }

    async fn synthesize(&self, text: &str, options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        let Some(binary) = self.binary() else {
            return Err(VoiceError::Unsupported(
                "espeak-ng (or espeak) not found on PATH".to_string(),
            ));
        };
        let program = binary.to_string_lossy().into_owned();
        let dir = tempfile::tempdir()
            .map_err(|e| VoiceError::Provider(format!("temp dir failed: {e}")))?;
        let wav_path = dir.path().join("speech.wav");
        let args = self.build_args(&wav_path, options);
        let output = run_command(
            &program,
            &args,
            Some(text.as_bytes()),
            Duration::from_secs(30),
        )
        .await?;
        if !output.status.success() {
            return Err(VoiceError::Provider(format!(
                "espeak-ng exited with {}: {}",
                output.status,
                truncate_for_error(String::from_utf8_lossy(&output.stderr).trim())
            )));
        }
        read_clip(&wav_path)
    }
}

/// `piper` adapter. Text goes through stdin; a local voice model file is
/// required and pointed to with [`PiperTts::model_path`].
#[derive(Debug, Clone)]
pub struct PiperTts {
    pub model_path: String,
    pub config_path: Option<String>,
}

impl PiperTts {
    pub fn new(model_path: impl Into<String>) -> Self {
        Self {
            model_path: model_path.into(),
            config_path: None,
        }
    }

    pub fn with_config(mut self, config_path: impl Into<String>) -> Self {
        self.config_path = Some(config_path.into());
        self
    }

    pub fn binary(&self) -> Option<std::path::PathBuf> {
        find_in_path("piper")
    }

    pub fn is_supported_platform() -> bool {
        true
    }

    pub fn info(&self) -> CommandTtsInfo {
        CommandTtsInfo {
            name: "piper-tts".to_string(),
            binary: self.binary(),
            platform_supported: Self::is_supported_platform(),
        }
    }

    /// `piper --model {model} [--config {config}] --output_file {out}`
    pub fn build_args(&self, out_path: &Path) -> Vec<String> {
        let mut args = vec!["--model".to_string(), self.model_path.clone()];
        if let Some(config) = &self.config_path {
            args.push("--config".to_string());
            args.push(config.clone());
        }
        args.push("--output_file".to_string());
        args.push(out_path.to_string_lossy().into_owned());
        args
    }
}

#[async_trait]
impl TtsEngine for PiperTts {
    fn name(&self) -> &str {
        "piper-tts"
    }

    async fn synthesize(&self, text: &str, _options: &TtsOptions) -> Result<AudioClip, VoiceError> {
        if !Path::new(&self.model_path).is_file() {
            return Err(VoiceError::Provider(format!(
                "piper model not found: {}",
                self.model_path
            )));
        }
        let Some(binary) = self.binary() else {
            return Err(VoiceError::Unsupported(
                "piper not found on PATH".to_string(),
            ));
        };
        let program = binary.to_string_lossy().into_owned();
        let dir = tempfile::tempdir()
            .map_err(|e| VoiceError::Provider(format!("temp dir failed: {e}")))?;
        let wav_path = dir.path().join("speech.wav");
        let args = self.build_args(&wav_path);
        let output = run_command(
            &program,
            &args,
            Some(text.as_bytes()),
            Duration::from_secs(60),
        )
        .await?;
        if !output.status.success() {
            return Err(VoiceError::Provider(format!(
                "piper exited with {}: {}",
                output.status,
                truncate_for_error(String::from_utf8_lossy(&output.stderr).trim())
            )));
        }
        read_clip(&wav_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcm::encode_wav;
    use axum::{routing::post, Json, Router};
    use std::net::SocketAddr;
    use std::path::PathBuf;

    async fn spawn_mock(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn mock_tts_records_texts_and_returns_tone_sized_by_text() {
        let tts = MockTts::new();
        let clip = tts
            .synthesize("hola", &TtsOptions::default())
            .await
            .unwrap();
        assert_eq!(tts.recorded_texts(), vec!["hola".to_string()]);
        assert_eq!(clip.sample_rate, 22050);
        // 4 bytes * 20 ms = 80 ms.
        assert_eq!(clip.duration_ms(), 80);
        assert!(clip.pcm.iter().any(|s| s.abs() > 0.1));
        tts.synthesize("adios", &TtsOptions::default())
            .await
            .unwrap();
        assert_eq!(tts.recorded_texts().len(), 2);
    }

    #[tokio::test]
    async fn openai_tts_posts_json_and_decodes_returned_wav() {
        #[derive(Clone, Default)]
        struct State {
            seen: Arc<Mutex<Option<serde_json::Value>>>,
        }
        let state = State::default();
        let app = Router::new()
            .route(
                "/v1/audio/speech",
                post(
                    |axum::extract::State(s): axum::extract::State<State>,
                     Json(body): Json<serde_json::Value>| async move {
                        *s.seen.lock().unwrap() = Some(body);
                        let tone = (0..2205)
                            .map(|i| (i as f32 * 0.1).sin() * 0.4)
                            .collect::<Vec<f32>>();
                        let wav = encode_wav(&tone, 22050).unwrap();
                        (axum::http::header::HeaderMap::new(), wav)
                    },
                ),
            )
            .with_state(state.clone());
        // No /v1 suffix on purpose: the adapter must append it.
        let base = spawn_mock(app).await;
        let tts = OpenAiCompatibleTts::new(base, None, "tts-1".to_string());
        let options = TtsOptions {
            voice: Some("nova".to_string()),
            language: None,
            rate: 1.25,
        };
        let clip = tts.synthesize("hola mundo", &options).await.unwrap();
        assert_eq!(clip.sample_rate, 22050);
        assert_eq!(clip.pcm.len(), 2205);
        let seen = state.seen.lock().unwrap().clone().unwrap();
        assert_eq!(seen["model"], "tts-1");
        assert_eq!(seen["input"], "hola mundo");
        assert_eq!(seen["voice"], "nova");
        assert_eq!(seen["response_format"], "wav");
        assert_eq!(seen["speed"], 1.25);
    }

    #[tokio::test]
    async fn openai_tts_default_voice_is_alloy_and_error_is_provider() {
        #[derive(Clone, Default)]
        struct State {
            seen: Arc<Mutex<Option<serde_json::Value>>>,
        }
        let state = State::default();
        let app = Router::new()
            .route(
                "/v1/audio/speech",
                post(
                    |axum::extract::State(s): axum::extract::State<State>,
                     Json(body): Json<serde_json::Value>| async move {
                        *s.seen.lock().unwrap() = Some(body);
                        (axum::http::StatusCode::BAD_REQUEST, "no voice")
                    },
                ),
            )
            .with_state(state.clone());
        let base = spawn_mock(app).await;
        let tts = OpenAiCompatibleTts::new(base, Some("k".to_string()), "tts-1".to_string());
        let err = tts
            .synthesize("hola", &TtsOptions::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, VoiceError::Provider(ref m) if m.contains("400")),
            "got {err:?}"
        );
        let seen = state.seen.lock().unwrap().clone().unwrap();
        assert_eq!(seen["voice"], "alloy");
    }

    #[test]
    fn sapi_script_reads_text_from_file_and_clamps_rate() {
        let script = WindowsSapiTts::build_script(
            Path::new(r"C:\tmp\text.txt"),
            Path::new(r"C:\tmp\out.wav"),
            99.0,
            None,
        );
        assert!(script.contains("$synth.Rate = 5"), "script: {script}");
        assert!(script.contains("Get-Content"), "script: {script}");
        assert!(script.contains("-Encoding UTF8"), "script: {script}");
        assert!(script.contains("SetOutputToWaveFile"), "script: {script}");
        let low = WindowsSapiTts::build_script(Path::new("t.txt"), Path::new("o.wav"), 0.0, None);
        assert!(low.contains("$synth.Rate = -5"), "script: {low}");
        let normal =
            WindowsSapiTts::build_script(Path::new("t.txt"), Path::new("o.wav"), 1.0, None);
        assert!(normal.contains("$synth.Rate = 0"), "script: {normal}");
    }

    #[test]
    fn sapi_script_escapes_quotes_in_voice_and_paths() {
        let evil_voice = "x'; Remove-Item -Recurse C:\\; '";
        let script = WindowsSapiTts::build_script(
            Path::new("t.txt"),
            Path::new("o.wav"),
            1.0,
            Some(evil_voice),
        );
        // Every quote must be doubled so the literal cannot break out.
        assert!(script.contains("x''; Remove-Item"), "script: {script}");
        assert!(!script.contains("SelectVoice('x';"), "script: {script}");
    }

    #[test]
    fn sapi_rate_mapping_clamps() {
        assert_eq!(sapi_rate(1.0), 0);
        assert_eq!(sapi_rate(2.0), 5);
        assert_eq!(sapi_rate(0.5), -3);
        assert_eq!(sapi_rate(100.0), 5);
        assert_eq!(sapi_rate(-100.0), -5);
    }

    #[test]
    fn sapi_available_matches_platform_expectation() {
        if cfg!(windows) {
            // PowerShell is present on any normal Windows dev machine, but
            // availability must at least agree with the PATH probe.
            assert_eq!(
                WindowsSapiTts::available(),
                find_in_path("powershell.exe").is_some() || find_in_path("powershell").is_some()
            );
        } else {
            assert!(!WindowsSapiTts::available());
        }
    }

    #[tokio::test]
    async fn sapi_synthesize_is_unsupported_off_windows() {
        if cfg!(windows) {
            return; // Real synthesis would speak aloud; never exercised here.
        }
        let err = WindowsSapiTts::new()
            .synthesize("hola", &TtsOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, VoiceError::Unsupported(_)), "got {err:?}");
    }

    #[test]
    fn mac_say_args_are_exact_and_platform_flag_matches() {
        let tts = MacSayTts::with_voice_rate(Some("Monica".to_string()), Some(180));
        let args = tts.build_args(
            Path::new("/tmp/text.txt"),
            Path::new("/tmp/out.wav"),
            &TtsOptions::default(),
        );
        let joined = args.join(" ");
        assert!(joined.contains("-v Monica"), "args: {joined}");
        assert!(joined.contains("-r 180"), "args: {joined}");
        assert!(
            joined.contains("--data-format=LEI16@22050"),
            "args: {joined}"
        );
        assert!(joined.ends_with("--file /tmp/text.txt"), "args: {joined}");
        assert_eq!(
            MacSayTts::is_supported_platform(),
            cfg!(target_os = "macos")
        );
        assert_eq!(tts.info().name, "mac-say-tts");
    }

    #[tokio::test]
    async fn mac_say_is_unsupported_off_macos() {
        if cfg!(target_os = "macos") {
            return;
        }
        let err = MacSayTts::new()
            .synthesize("hola", &TtsOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, VoiceError::Unsupported(_)), "got {err:?}");
    }

    #[test]
    fn espeak_args_include_stdin_and_rate() {
        let tts = EspeakTts {
            voice: Some("es".to_string()),
            words_per_minute: None,
        };
        let options = TtsOptions {
            rate: 1.0,
            ..Default::default()
        };
        let args = tts.build_args(Path::new("/tmp/out.wav"), &options);
        assert_eq!(args[0], "-w");
        assert!(args.iter().any(|a| a == "--stdin"));
        assert!(args.windows(2).any(|w| w == ["-s", "175"]));
        assert!(args.windows(2).any(|w| w == ["-v", "es"]));
        assert_eq!(
            tts.info().platform_supported,
            EspeakTts::is_supported_platform()
        );
    }

    #[test]
    fn piper_args_include_model_and_output() {
        let tts = PiperTts::new("/models/es.onnx").with_config("/models/es.onnx.json");
        let args = tts.build_args(Path::new("/tmp/out.wav"));
        assert!(args.windows(2).any(|w| w == ["--model", "/models/es.onnx"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--config", "/models/es.onnx.json"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--output_file", "/tmp/out.wav"]));
        let plain = PiperTts::new("model.onnx");
        assert!(!plain
            .build_args(Path::new("o.wav"))
            .iter()
            .any(|a| a == "--config"));
    }

    #[test]
    fn wpm_conversion_scales_with_rate() {
        assert_eq!(wpm_for_rate(175, 1.0), 175);
        assert_eq!(wpm_for_rate(175, 2.0), 350);
        assert_eq!(wpm_for_rate(175, 0.0), 175);
        assert_eq!(wpm_for_rate(175, -3.0), 175);
    }

    #[test]
    fn clip_duration_ms_handles_zero_rate() {
        let clip = AudioClip {
            pcm: vec![0.0; 16000],
            sample_rate: 16000,
        };
        assert_eq!(clip.duration_ms(), 1000);
        assert_eq!(
            AudioClip {
                pcm: vec![0.0],
                sample_rate: 0
            }
            .duration_ms(),
            0
        );
    }

    #[allow(dead_code)]
    fn _pathbuf_type(_: PathBuf) {}
}
