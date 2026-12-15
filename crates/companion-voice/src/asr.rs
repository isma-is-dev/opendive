//! Speech-to-text engines.
//!
//! [`AsrEngine`] is the boundary every adapter implements. Production
//! adapters talk to local servers only:
//!
//! - [`OpenAiCompatibleAsr`] posts a 16 kHz WAV as multipart form data to
//!   `{base}/audio/transcriptions` (whisper.cpp server, faster-whisper-server,
//!   speaches or any OpenAI-compatible endpoint).
//! - [`HexServiceAsr`] posts a WAV to a running Hex local service
//!   (`POST /transcriptions`, bearer token from Hex's `local-api.json`; see
//!   `docs/research/rune-and-hex.md` §5.3). Hex's transcription models are
//!   downloaded by Hex itself — Companion never handles model weights here.
//! - [`WhisperCliAsr`] shells out to a local `whisper.cpp` binary.
//!
//! [`ScriptedAsr`] is a test double returning queued transcripts (or a
//! closure's results) without any audio hardware or server.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use companion_protocol::AsrOptions;
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

use crate::pcm::{encode_wav, to_16k_mono};
use crate::{find_in_path, truncate_for_error, VoiceError};

/// One finished transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub text: String,
    pub language: Option<String>,
    pub duration_ms: u64,
}

impl Transcript {
    pub fn new(text: impl Into<String>, language: Option<String>, duration_ms: u64) -> Self {
        Self {
            text: text.into(),
            language,
            duration_ms,
        }
    }
}

fn audio_duration_ms(samples: usize, sample_rate: u32) -> u64 {
    if sample_rate == 0 {
        0
    } else {
        samples as u64 * 1000 / sample_rate as u64
    }
}

/// Normalise a provider base URL so it ends with `/v1`.
/// `http://127.0.0.1:8081`, `http://127.0.0.1:8081/` and
/// `http://127.0.0.1:8081/v1` all become `http://127.0.0.1:8081/v1`.
pub(crate) fn ensure_v1_base(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

/// Speech-to-text engine.
#[async_trait]
pub trait AsrEngine: Send + Sync {
    fn name(&self) -> &str;
    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
    ) -> Result<Transcript, VoiceError>;
}

#[derive(Debug, Deserialize)]
struct OpenAiTranscription {
    #[serde(default)]
    text: String,
    #[serde(default)]
    language: Option<String>,
}

/// ASR client for OpenAI-compatible transcription servers.
///
/// `base_url` may be given with or without the trailing `/v1`; the
/// transcriptions endpoint is always `{base}/v1/audio/transcriptions`.
/// The audio is converted to 16 kHz mono WAV before upload.
pub struct OpenAiCompatibleAsr {
    base_url: String,
    api_key: Option<String>,
    model: String,
    client: reqwest::Client,
}

impl OpenAiCompatibleAsr {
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
            base_url: ensure_v1_base(&base_url),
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
impl AsrEngine for OpenAiCompatibleAsr {
    fn name(&self) -> &str {
        "openai-compatible-asr"
    }

    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
    ) -> Result<Transcript, VoiceError> {
        let wav = encode_wav(&to_16k_mono(pcm, sample_rate), 16000)?;
        let mut form = Form::new()
            .part(
                "file",
                Part::bytes(wav)
                    .file_name("audio.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| VoiceError::Provider(format!("invalid wav part: {e}")))?,
            )
            .text("model", self.model.clone())
            .text("response_format", "json");
        if let Some(language) = &options.language {
            if !language.trim().is_empty() {
                form = form.text("language", language.clone());
            }
        }
        let url = format!("{}/audio/transcriptions", self.base_url);
        let mut request = self.client.post(&url).multipart(form);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|e| VoiceError::Provider(format!("POST {url} failed: {e}")))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| VoiceError::Provider(format!("reading ASR response failed: {e}")))?;
        if !status.is_success() {
            return Err(VoiceError::Provider(format!(
                "ASR provider returned HTTP {status}: {}",
                truncate_for_error(&body)
            )));
        }
        let parsed: OpenAiTranscription = serde_json::from_str(&body).map_err(|e| {
            VoiceError::Provider(format!(
                "could not parse ASR response ({e}): {}",
                truncate_for_error(&body)
            ))
        })?;
        Ok(Transcript {
            text: parsed.text,
            language: parsed.language,
            duration_ms: audio_duration_ms(pcm.len(), sample_rate),
        })
    }
}

/// Client for a running Hex local service.
///
/// Per `docs/research/rune-and-hex.md` §5.3, a running Hex app publishes
/// `local-api.json` (port + bearer token) and serves
/// `POST http://127.0.0.1:<port>/transcriptions` with a WAV body and a
/// transcript back, authenticated with `Authorization: Bearer <token>`.
/// Point `base_url` at that origin (no `/v1` suffix — Hex is not
/// OpenAI-shaped). The reply parser accepts a JSON `text`/`transcript`
/// field or a plain-text body, matching the documented "WAV in →
/// transcript" contract without depending on fields the research did not
/// pin down.
pub struct HexServiceAsr {
    base_url: String,
    token: Option<String>,
    model: Option<String>,
    client: reqwest::Client,
}

impl HexServiceAsr {
    pub fn new(base_url: String, token: Option<String>) -> Self {
        Self::with_client(base_url, token, reqwest::Client::new())
    }

    pub fn with_client(base_url: String, token: Option<String>, client: reqwest::Client) -> Self {
        Self {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            token,
            model: None,
            client,
        }
    }

    /// Select the Hex transcription model (required by Hex 3.x
    /// `POST /transcriptions?model=<id>`; discovered from Hex settings).
    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model.filter(|m| !m.trim().is_empty());
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

#[async_trait]
impl AsrEngine for HexServiceAsr {
    fn name(&self) -> &str {
        "hex-service-asr"
    }

    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
    ) -> Result<Transcript, VoiceError> {
        let wav = encode_wav(&to_16k_mono(pcm, sample_rate), 16000)?;
        let url = format!("{}/transcriptions", self.base_url);
        let mut base_query: Vec<(&str, String)> = Vec::new();
        if let Some(model) = &self.model {
            base_query.push(("model", model.clone()));
        }
        let language = options.language.as_deref().and_then(hex_language);
        let mut query = base_query.clone();
        if let Some(lang) = &language {
            query.push(("language", lang.clone()));
        }
        let (mut status, mut body) = post_hex_transcription(
            &self.client,
            &url,
            self.token.as_deref(),
            &query,
            wav.clone(),
        )
        .await?;
        // Hex returns {"code":"unsupported-model"} when the model/language
        // combination is rejected (e.g. parakeet with "en-US" instead of "en").
        // Retry without the language hint so Hex uses its own saved language.
        if status == 400 && body.contains("unsupported-model") && language.is_some() {
            (status, body) =
                post_hex_transcription(&self.client, &url, self.token.as_deref(), &base_query, wav)
                    .await?;
        }
        if !(200..300).contains(&status) {
            let detail = if body.contains("unsupported-model") {
                format!(
                    "Hex rejected the transcription model '{}' (HTTP {status}: {}). Select an installed model in Hex (hex model list) or update Hex.",
                    self.model.as_deref().unwrap_or("(none)"),
                    truncate_for_error(&body)
                )
            } else {
                format!(
                    "Hex service returned HTTP {status}: {}",
                    truncate_for_error(&body)
                )
            };
            return Err(VoiceError::Provider(detail));
        }
        let (text, language) = parse_hex_body(&body);
        Ok(Transcript {
            text,
            language,
            duration_ms: audio_duration_ms(pcm.len(), sample_rate),
        })
    }
}

/// Hex accepts primary language tags (e.g. "en", "es") and rejects locales
/// like "en-US" with a misleading "unsupported-model" error.
fn hex_language(raw: &str) -> Option<String> {
    let primary = raw.trim().split(['-', '_']).next().unwrap_or("").trim();
    if primary.is_empty() || primary.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(primary.to_ascii_lowercase())
    }
}

async fn post_hex_transcription(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    query: &[(&str, String)],
    wav: Vec<u8>,
) -> Result<(u16, String), VoiceError> {
    let mut request = client
        .post(url)
        .query(query)
        .header(reqwest::header::CONTENT_TYPE, "audio/wav")
        .body(wav);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|e| VoiceError::Provider(format!("POST {url} failed: {e}")))?;
    let status = response.status().as_u16();
    let body = response
        .text()
        .await
        .map_err(|e| VoiceError::Provider(format!("reading Hex response failed: {e}")))?;
    Ok((status, body))
}

fn parse_hex_body(body: &str) -> (String, Option<String>) {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let text = value
            .get("text")
            .or_else(|| value.get("transcript"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let Some(text) = text {
            let language = value
                .get("language")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            return (text, language);
        }
    }
    (body.trim().to_string(), None)
}

/// Locates/installs-status helper for the external `hex` binary.
#[derive(Debug, Clone, Copy, Default)]
pub struct HexProbe;

impl HexProbe {
    /// Find the `hex` executable in `PATH`, if installed.
    pub fn detect_hex() -> Option<PathBuf> {
        find_in_path("hex")
    }

    /// One-line human-readable status for diagnostics/settings UI.
    pub fn status_line() -> String {
        match Self::detect_hex() {
            Some(path) => format!("hex found at {}", path.display()),
            None => "hex not found in PATH".to_string(),
        }
    }

    pub fn is_available() -> bool {
        Self::detect_hex().is_some()
    }
}

/// ASR adapter shelling out to a local `whisper.cpp` CLI binary.
///
/// Writes a temporary 16 kHz WAV, runs
/// `{binary} -m {model} -f {wav} -nt -oj -of {out_prefix}`, then reads the
/// JSON sidecar (falling back to stdout text). Calls time out after 120 s.
#[derive(Debug, Clone)]
pub struct WhisperCliAsr {
    pub binary: String,
    pub model_path: String,
    pub threads: Option<u32>,
}

impl WhisperCliAsr {
    pub fn new(binary: impl Into<String>, model_path: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
            model_path: model_path.into(),
            threads: None,
        }
    }

    pub fn with_threads(mut self, threads: u32) -> Self {
        self.threads = Some(threads);
        self
    }

    /// True only when both the binary and the model file exist.
    pub fn detect(&self) -> bool {
        Self::binary_exists(&self.binary) && Path::new(&self.model_path).is_file()
    }

    fn binary_exists(binary: &str) -> bool {
        Path::new(binary).is_file() || find_in_path(binary).is_some()
    }

    fn build_args(&self, wav_path: &Path, out_prefix: &Path, options: &AsrOptions) -> Vec<String> {
        let mut args = vec![
            "-m".to_string(),
            self.model_path.clone(),
            "-f".to_string(),
            wav_path.to_string_lossy().into_owned(),
            "-nt".to_string(),
            "-oj".to_string(),
            "-of".to_string(),
            out_prefix.to_string_lossy().into_owned(),
        ];
        if let Some(language) = &options.language {
            if !language.trim().is_empty() {
                args.push("--language".to_string());
                args.push(language.clone());
            }
        }
        if let Some(threads) = self.threads {
            args.push("-t".to_string());
            args.push(threads.to_string());
        }
        args
    }
}

#[async_trait]
impl AsrEngine for WhisperCliAsr {
    fn name(&self) -> &str {
        "whisper-cli-asr"
    }

    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
    ) -> Result<Transcript, VoiceError> {
        if !Self::binary_exists(&self.binary) {
            return Err(VoiceError::Provider(format!(
                "whisper binary not found: {}",
                self.binary
            )));
        }
        if !Path::new(&self.model_path).is_file() {
            return Err(VoiceError::Provider(format!(
                "whisper model not found: {}",
                self.model_path
            )));
        }
        let wav = encode_wav(&to_16k_mono(pcm, sample_rate), 16000)?;
        let dir = tempfile::tempdir()
            .map_err(|e| VoiceError::Provider(format!("temp dir failed: {e}")))?;
        let wav_path = dir.path().join("segment.wav");
        std::fs::write(&wav_path, &wav).map_err(VoiceError::Io)?;
        let out_prefix = dir.path().join("segment");
        let args = self.build_args(&wav_path, &out_prefix, options);
        let run = async {
            tokio::process::Command::new(&self.binary)
                .args(&args)
                .kill_on_drop(true)
                .output()
                .await
        };
        let output = tokio::time::timeout(Duration::from_secs(120), run)
            .await
            .map_err(|_| VoiceError::Provider("whisper-cli timed out after 120s".to_string()))?
            .map_err(|e| VoiceError::Provider(format!("failed to run {}: {e}", self.binary)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(VoiceError::Provider(format!(
                "whisper-cli exited with {}: {}",
                output.status,
                truncate_for_error(stderr.trim())
            )));
        }
        let json_path = out_prefix.with_extension("json");
        let text = match std::fs::read_to_string(&json_path) {
            Ok(json) => extract_whisper_text(&json)
                .unwrap_or_else(|| String::from_utf8_lossy(&output.stdout).trim().to_string()),
            Err(_) => String::from_utf8_lossy(&output.stdout).trim().to_string(),
        };
        Ok(Transcript {
            text,
            language: options.language.clone(),
            duration_ms: audio_duration_ms(pcm.len(), sample_rate),
        })
    }
}

/// Extract text from whisper.cpp `-oj` JSON output. Modern builds emit
/// `{"transcription":[{"text": "..."}, ...]}`; older/flavoured builds may
/// carry a top-level `text`.
fn extract_whisper_text(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(text) = value.get("text").and_then(|v| v.as_str()) {
        return Some(text.trim().to_string());
    }
    let segments = value.get("transcription")?.as_array()?;
    let joined: Vec<&str> = segments
        .iter()
        .filter_map(|s| s.get("text").and_then(|v| v.as_str()))
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined.join(" "))
    }
}

/// One recorded call to [`ScriptedAsr`], for test assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptedAsrCall {
    pub samples: usize,
    pub sample_rate: u32,
    pub language: Option<String>,
}

type ScriptedHandler =
    Arc<dyn Fn(&[f32], u32, &AsrOptions) -> Result<Transcript, VoiceError> + Send + Sync>;

#[derive(Default)]
struct ScriptedInner {
    queue: VecDeque<Transcript>,
    handler: Option<ScriptedHandler>,
    calls: Vec<ScriptedAsrCall>,
}

/// Test double ASR engine: returns queued transcripts in order, or delegates
/// to a closure when one is installed. Every call is recorded. Running past
/// the end of the queue is an explicit error, never a silent empty result.
#[derive(Clone, Default)]
pub struct ScriptedAsr {
    inner: Arc<Mutex<ScriptedInner>>,
}

impl ScriptedAsr {
    pub fn new(transcripts: Vec<Transcript>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ScriptedInner {
                queue: transcripts.into(),
                handler: None,
                calls: Vec::new(),
            })),
        }
    }

    pub fn from_texts(texts: Vec<String>) -> Self {
        Self::new(
            texts
                .into_iter()
                .map(|text| Transcript {
                    text,
                    language: None,
                    duration_ms: 0,
                })
                .collect(),
        )
    }

    pub fn with_handler<F>(handler: F) -> Self
    where
        F: Fn(&[f32], u32, &AsrOptions) -> Result<Transcript, VoiceError> + Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(Mutex::new(ScriptedInner {
                queue: VecDeque::new(),
                handler: Some(Arc::new(handler)),
                calls: Vec::new(),
            })),
        }
    }

    pub fn calls(&self) -> Vec<ScriptedAsrCall> {
        self.inner
            .lock()
            .map(|g| g.calls.clone())
            .unwrap_or_default()
    }

    pub fn call_count(&self) -> usize {
        self.inner.lock().map(|g| g.calls.len()).unwrap_or_default()
    }
}

#[async_trait]
impl AsrEngine for ScriptedAsr {
    fn name(&self) -> &str {
        "scripted-asr"
    }

    async fn transcribe(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
    ) -> Result<Transcript, VoiceError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| VoiceError::Provider("scripted ASR lock poisoned".to_string()))?;
        guard.calls.push(ScriptedAsrCall {
            samples: pcm.len(),
            sample_rate,
            language: options.language.clone(),
        });
        if let Some(handler) = &guard.handler {
            return handler(pcm, sample_rate, options);
        }
        guard.queue.pop_front().ok_or_else(|| {
            VoiceError::Provider("ScriptedAsr: no queued transcript left".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Bytes, extract::Multipart, routing::post, Json, Router};
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::Arc;

    /// Spawn an axum mock server on an ephemeral loopback port.
    async fn spawn_mock(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn pcm_100ms() -> Vec<f32> {
        (0..1600).map(|i| (i as f32 * 0.01).sin() * 0.4).collect()
    }

    #[tokio::test]
    async fn openai_asr_posts_multipart_and_parses_json() {
        #[derive(Clone, Default)]
        struct State {
            fields: Arc<Mutex<HashMap<String, String>>>,
            saw_wav: Arc<Mutex<bool>>,
        }
        let state = State::default();
        let app =
            Router::new()
                .route(
                    "/v1/audio/transcriptions",
                    post(
                        |axum::extract::State(s): axum::extract::State<State>,
                         mut mp: Multipart| async move {
                            while let Some(field) = mp.next_field().await.unwrap() {
                                let name = field.name().unwrap_or_default().to_string();
                                if name == "file" {
                                    let bytes = field.bytes().await.unwrap();
                                    *s.saw_wav.lock().unwrap() = !bytes.is_empty();
                                } else {
                                    let text = field.text().await.unwrap_or_default();
                                    s.fields.lock().unwrap().insert(name, text);
                                }
                            }
                            Json(serde_json::json!({"text": "hola mundo", "language": "es"}))
                        },
                    ),
                )
                .with_state(state.clone());
        let base = spawn_mock(app).await;
        // Deliberately pass a base without /v1 to prove it is appended.
        let asr =
            OpenAiCompatibleAsr::new(base, Some("test-key".to_string()), "whisper-1".to_string());
        let out = asr
            .transcribe(&pcm_100ms(), 16000, &AsrOptions::default())
            .await
            .unwrap();
        assert_eq!(out.text, "hola mundo");
        assert_eq!(out.language.as_deref(), Some("es"));
        assert_eq!(out.duration_ms, 100);
        let fields = state.fields.lock().unwrap();
        assert_eq!(fields.get("model").map(|s| s.as_str()), Some("whisper-1"));
        assert_eq!(
            fields.get("response_format").map(|s| s.as_str()),
            Some("json")
        );
        assert!(*state.saw_wav.lock().unwrap());
    }

    #[tokio::test]
    async fn openai_asr_maps_error_status_to_provider_error() {
        let app = Router::new().route(
            "/v1/audio/transcriptions",
            post(|| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
        );
        let base = spawn_mock(app).await;
        let asr = OpenAiCompatibleAsr::new(format!("{base}/v1"), None, "whisper-1".to_string());
        let err = asr
            .transcribe(&pcm_100ms(), 16000, &AsrOptions::default())
            .await
            .unwrap_err();
        match err {
            VoiceError::Provider(msg) => assert!(msg.contains("500"), "msg: {msg}"),
            other => panic!("expected Provider error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn openai_asr_includes_language_when_set() {
        #[derive(Clone, Default)]
        struct State {
            fields: Arc<Mutex<HashMap<String, String>>>,
        }
        let state = State::default();
        let app =
            Router::new()
                .route(
                    "/v1/audio/transcriptions",
                    post(
                        |axum::extract::State(s): axum::extract::State<State>,
                         mut mp: Multipart| async move {
                            while let Some(field) = mp.next_field().await.unwrap() {
                                if let Ok(text) = field.text().await {
                                    // text() consumes non-file fields; file field errors and is skipped.
                                    s.fields
                                        .lock()
                                        .unwrap()
                                        .insert("language".to_string(), text);
                                }
                            }
                            Json(serde_json::json!({"text": "hola"}))
                        },
                    ),
                )
                .with_state(state.clone());
        let base = spawn_mock(app).await;
        let asr = OpenAiCompatibleAsr::new(base, None, "m".to_string());
        let options = AsrOptions {
            language: Some("es".to_string()),
            partial: false,
        };
        asr.transcribe(&pcm_100ms(), 16000, &options).await.unwrap();
        let fields = state.fields.lock().unwrap();
        assert_eq!(fields.get("language").map(|s| s.as_str()), Some("es"));
    }

    #[tokio::test]
    async fn hex_service_posts_wav_with_bearer_and_parses_json() {
        #[derive(Clone, Default)]
        struct State {
            auth: Arc<Mutex<Option<String>>>,
            content_type: Arc<Mutex<Option<String>>>,
            query: Arc<Mutex<Option<String>>>,
        }
        let state = State::default();
        let app = Router::new()
            .route(
                "/transcriptions",
                post(
                    |axum::extract::State(s): axum::extract::State<State>,
                     uri: axum::http::Uri,
                     headers: axum::http::HeaderMap,
                     body: Bytes| async move {
                        *s.auth.lock().unwrap() = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(|s| s.to_string());
                        *s.content_type.lock().unwrap() = headers
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .map(|s| s.to_string());
                        *s.query.lock().unwrap() = uri.query().map(|q| q.to_string());
                        assert!(!body.is_empty());
                        Json(serde_json::json!({"text": "hola desde hex", "language": "es"}))
                    },
                ),
            )
            .with_state(state.clone());
        let base = spawn_mock(app).await;
        let asr = HexServiceAsr::new(base, Some("s3cret".to_string()))
            .with_model(Some("parakeet_v3".to_string()));
        let out = asr
            .transcribe(
                &pcm_100ms(),
                48000,
                &AsrOptions {
                    language: Some("es".into()),
                    partial: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(out.text, "hola desde hex");
        assert_eq!(out.language.as_deref(), Some("es"));
        assert_eq!(state.auth.lock().unwrap().as_deref(), Some("Bearer s3cret"));
        let ct = state.content_type.lock().unwrap();
        assert!(
            ct.as_deref().unwrap_or_default().contains("audio/wav"),
            "ct: {ct:?}"
        );
        let query = state.query.lock().unwrap().clone().unwrap_or_default();
        assert!(query.contains("model=parakeet_v3"), "query: {query}");
        assert!(query.contains("language=es"), "query: {query}");
    }

    #[tokio::test]
    async fn hex_service_maps_error_status_to_provider_error() {
        let app = Router::new().route(
            "/transcriptions",
            post(|| async { (axum::http::StatusCode::SERVICE_UNAVAILABLE, "no hex") }),
        );
        let base = spawn_mock(app).await;
        let asr = HexServiceAsr::new(base, None);
        let err = asr
            .transcribe(&pcm_100ms(), 16000, &AsrOptions::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, VoiceError::Provider(ref m) if m.contains("503")),
            "got {err:?}"
        );
    }

    #[test]
    fn hex_language_reduces_locales_to_primary_subtag() {
        assert_eq!(hex_language("en-US"), Some("en".into()));
        assert_eq!(hex_language("es_ES"), Some("es".into()));
        assert_eq!(hex_language(" ES "), Some("es".into()));
        assert_eq!(hex_language("auto"), None);
        assert_eq!(hex_language(""), None);
    }

    #[tokio::test]
    async fn hex_service_sends_primary_language_and_retries_without_language_hint() {
        #[derive(Clone, Default)]
        struct State {
            queries: Arc<Mutex<Vec<String>>>,
        }
        let state = State::default();
        let app =
            Router::new()
                .route(
                    "/transcriptions",
                    post(
                        |axum::extract::State(s): axum::extract::State<State>,
                         uri: axum::http::Uri| async move {
                            let query = uri.query().unwrap_or("").to_string();
                            s.queries.lock().unwrap().push(query.clone());
                            if query.contains("language=") {
                                // Simulate Hex rejecting e.g. a language/model mismatch.
                                (
                                    axum::http::StatusCode::BAD_REQUEST,
                                    Json(serde_json::json!({"code":"unsupported-model"})),
                                )
                            } else {
                                (
                                    axum::http::StatusCode::OK,
                                    Json(serde_json::json!({"transcript":"hola","language":"es"})),
                                )
                            }
                        },
                    ),
                )
                .with_state(state.clone());
        let base = spawn_mock(app).await;
        let asr = HexServiceAsr::new(base, None).with_model(Some("parakeet_v3".into()));
        let out = asr
            .transcribe(
                &pcm_100ms(),
                16000,
                &AsrOptions {
                    language: Some("es-ES".into()),
                    partial: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(out.text, "hola");
        let queries = state.queries.lock().unwrap().clone();
        assert_eq!(queries.len(), 2, "queries: {queries:?}");
        assert!(queries[0].contains("model=parakeet_v3"), "{:?}", queries[0]);
        assert!(queries[0].contains("language=es"), "{:?}", queries[0]);
        assert!(!queries[0].contains("es-ES"), "{:?}", queries[0]);
        assert_eq!(queries[1], "model=parakeet_v3");
    }

    #[test]
    fn ensure_v1_base_normalises_suffixes() {
        assert_eq!(
            ensure_v1_base("http://127.0.0.1:8081"),
            "http://127.0.0.1:8081/v1"
        );
        assert_eq!(
            ensure_v1_base("http://127.0.0.1:8081/"),
            "http://127.0.0.1:8081/v1"
        );
        assert_eq!(
            ensure_v1_base("http://127.0.0.1:8081/v1"),
            "http://127.0.0.1:8081/v1"
        );
        assert_eq!(
            ensure_v1_base("http://127.0.0.1:8081/v1/"),
            "http://127.0.0.1:8081/v1"
        );
    }

    #[test]
    fn whisper_cli_detect_is_false_for_missing_binary_and_model() {
        let asr = WhisperCliAsr::new(
            "definitely-not-a-real-whisper-binary-xyz",
            "/nonexistent/model.bin",
        );
        assert!(!asr.detect());
    }

    #[tokio::test]
    async fn whisper_cli_transcribe_errors_when_model_missing() {
        let asr = WhisperCliAsr::new(
            "definitely-not-a-real-whisper-binary-xyz",
            "/nonexistent/model.bin",
        );
        let err = asr
            .transcribe(&pcm_100ms(), 16000, &AsrOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, VoiceError::Provider(_)), "got {err:?}");
    }

    #[test]
    fn whisper_cli_args_include_language_and_threads() {
        let asr = WhisperCliAsr::new("whisper-cli", "/models/ggml.bin").with_threads(4);
        let options = AsrOptions {
            language: Some("es".to_string()),
            partial: false,
        };
        let args = asr.build_args(Path::new("/tmp/in.wav"), Path::new("/tmp/out"), &options);
        assert!(!args.contains(&"whisper-cli".to_string())); // binary is not an arg
        assert!(args.windows(2).any(|w| w == ["-m", "/models/ggml.bin"]));
        assert!(args.windows(2).any(|w| w == ["--language", "es"]));
        assert!(args.windows(2).any(|w| w == ["-t", "4"]));
        assert!(args.iter().any(|a| a == "-oj") && args.iter().any(|a| a == "-nt"));
    }

    #[test]
    fn whisper_json_extraction_handles_both_shapes() {
        let modern = r#"{"transcription":[{"text":" hola"},{"text":" mundo"}]}"#;
        assert_eq!(extract_whisper_text(modern).as_deref(), Some("hola mundo"));
        let flat = r#"{"text":"hola"}"#;
        assert_eq!(extract_whisper_text(flat).as_deref(), Some("hola"));
        assert_eq!(extract_whisper_text("not json"), None);
    }

    #[tokio::test]
    async fn scripted_asr_returns_queue_and_records_calls() {
        let asr = ScriptedAsr::from_texts(vec!["uno".to_string(), "dos".to_string()]);
        let a = asr
            .transcribe(&[0.0; 160], 16000, &AsrOptions::default())
            .await
            .unwrap();
        let b = asr
            .transcribe(&[0.0; 320], 48000, &AsrOptions::default())
            .await
            .unwrap();
        assert_eq!((a.text.as_str(), b.text.as_str()), ("uno", "dos"));
        assert_eq!(asr.call_count(), 2);
        assert_eq!(asr.calls()[1].sample_rate, 48000);
        let err = asr
            .transcribe(&[], 16000, &AsrOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, VoiceError::Provider(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn scripted_asr_handler_closure_is_used() {
        let asr = ScriptedAsr::with_handler(|pcm, rate, _opts| {
            Ok(Transcript::new(
                format!("{} samples @ {rate}", pcm.len()),
                None,
                0,
            ))
        });
        let out = asr
            .transcribe(&[0.0; 42], 16000, &AsrOptions::default())
            .await
            .unwrap();
        assert_eq!(out.text, "42 samples @ 16000");
    }

    #[test]
    fn hex_probe_status_line_never_panics() {
        let line = HexProbe::status_line();
        assert!(!line.is_empty());
        assert_eq!(HexProbe::is_available(), HexProbe::detect_hex().is_some());
    }

    #[test]
    fn duration_helper_handles_zero_rate() {
        assert_eq!(audio_duration_ms(16000, 16000), 1000);
        assert_eq!(audio_duration_ms(16000, 0), 0);
    }

    // SocketAddr is referenced by spawn_mock's type inference in some
    // configurations; keep the import honest.
    #[allow(dead_code)]
    fn _addr_type(_: SocketAddr) {}
}
