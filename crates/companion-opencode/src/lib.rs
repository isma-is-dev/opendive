//! Client for the OpenCode server API, used by Companion's Code Mode.
//!
//! Companion does not reimplement a coding agent: Code Mode talks to the
//! official OpenCode server (`opencode serve`) over HTTP + SSE and optionally
//! falls back to the `opencode` CLI for one-shot prompts when a server is not
//! running. The client is deliberately tolerant when decoding responses that
//! changed across OpenCode versions, while staying strict about transport and
//! authentication errors.

use std::path::PathBuf;
use std::time::Duration;

use eventsource_stream::Eventsource;
use futures_util::stream::{BoxStream, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:4096";

#[derive(Debug, Error, Clone)]
pub enum OpenCodeError {
    #[error("HTTP error {status}: {message}")]
    Http { status: u16, message: String },
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("timed out after {0} ms")]
    Timeout(u64),
    #[error("cancelled")]
    Cancelled,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("CLI error: {0}")]
    Cli(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeHealth {
    pub healthy: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSession {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub updated_at: Option<i64>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAgent {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeProviders {
    pub providers: Vec<OpenCodeProviderInfo>,
    #[serde(default)]
    pub default: Option<OpenCodeModelRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeProviderInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub models: Vec<OpenCodeModelInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeModelInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeModelRef {
    #[serde(alias = "providerID", alias = "providerId")]
    pub provider_id: String,
    #[serde(alias = "modelID", alias = "modelId")]
    pub model_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(default)]
    pub parts: Vec<Value>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodePromptRequest {
    pub text: String,
    #[serde(default)]
    pub model: Option<OpenCodeModelRef>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub system: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeEvent {
    #[serde(rename = "type")]
    pub event_type: String,
    #[serde(default)]
    pub properties: Value,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeCliInfo {
    pub path: PathBuf,
    pub version: Option<String>,
}

/// Validate identifiers interpolated into URL paths so a hostile session id
/// cannot escape the intended endpoint.
fn validate_id(id: &str) -> Result<(), OpenCodeError> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || id.contains("..")
    {
        return Err(OpenCodeError::InvalidRequest(format!("invalid OpenCode identifier: '{id}'")));
    }
    Ok(())
}

#[derive(Clone)]
pub struct OpenCodeClient {
    base_url: String,
    client: reqwest::Client,
    headers: HeaderMap,
    timeout: Duration,
}

impl OpenCodeClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url,
            client,
            headers: HeaderMap::new(),
            timeout: Duration::from_secs(30),
        }
    }

    /// Build a client from `OPENCODE_SERVER_URL` (default `http://127.0.0.1:4096`).
    pub fn from_env() -> Self {
        let url = std::env::var("OPENCODE_SERVER_URL").unwrap_or_else(|_| DEFAULT_SERVER_URL.to_string());
        Self::new(url)
    }

    pub fn with_basic_auth(mut self, username: impl AsRef<str>, password: Option<&str>) -> Self {
        let raw = match password {
            Some(pass) => format!("{}:{}", username.as_ref(), pass),
            None => format!("{}:", username.as_ref()),
        };
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
        if let Ok(value) = HeaderValue::from_str(&format!("Basic {encoded}")) {
            self.headers.insert(AUTHORIZATION, value);
        }
        self
    }

    /// Build a client with credentials from OPENCODE_SERVER_USERNAME /
    /// OPENCODE_SERVER_PASSWORD when present.
    pub fn from_env_with_auth() -> Self {
        let mut client = Self::from_env();
        if let Ok(user) = std::env::var("OPENCODE_SERVER_USERNAME") {
            if !user.is_empty() {
                let pass = std::env::var("OPENCODE_SERVER_PASSWORD").ok();
                client = client.with_basic_auth(user, pass.as_deref());
            }
        }
        client
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        if let (Ok(name), Ok(value)) = (
            reqwest::header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            self.headers.insert(name, value);
        }
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    async fn send_json(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, OpenCodeError> {
        let mut request = self.client.request(method.clone(), self.url(path)).headers(self.headers.clone());
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = tokio::time::timeout(self.timeout, request.send())
            .await
            .map_err(|_| OpenCodeError::Timeout(self.timeout.as_millis() as u64))?
            .map_err(|e| OpenCodeError::Network(e.to_string()))?;
        let status = response.status();
        let bytes = tokio::time::timeout(self.timeout, response.bytes())
            .await
            .map_err(|_| OpenCodeError::Timeout(self.timeout.as_millis() as u64))?
            .map_err(|e| OpenCodeError::Network(e.to_string()))?;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(OpenCodeError::Unauthorized(truncate(&String::from_utf8_lossy(&bytes))));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(OpenCodeError::NotFound(format!("{method} {path}: {}", truncate(&String::from_utf8_lossy(&bytes)))));
        }
        if !status.is_success() {
            return Err(OpenCodeError::Http {
                status: status.as_u16(),
                message: truncate(&String::from_utf8_lossy(&bytes)),
            });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| OpenCodeError::InvalidResponse(format!("invalid JSON from {path}: {e}")))
    }

    pub fn server_url(&self) -> String {
        self.base_url.clone()
    }

    /// Check whether an OpenCode server is reachable. Tries `/global/health`,
    /// then `/app`, then `/config` so it works across server versions.
    pub async fn health(&self) -> Result<OpenCodeHealth, OpenCodeError> {
        for path in ["/global/health", "/app", "/config"] {
            match self.send_json(reqwest::Method::GET, path, None).await {
                Ok(raw) => {
                    let healthy = raw.get("healthy").and_then(|v| v.as_bool()).unwrap_or(true);
                    let version = raw
                        .get("version")
                        .or_else(|| raw.get("info").and_then(|i| i.get("version")))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    return Ok(OpenCodeHealth { healthy, version, raw });
                }
                Err(OpenCodeError::NotFound(_)) => continue,
                Err(OpenCodeError::InvalidResponse(_)) => continue,
                Err(other) => return Err(other),
            }
        }
        Ok(OpenCodeHealth { healthy: false, version: None, raw: Value::Null })
    }

    pub async fn list_sessions(&self) -> Result<Vec<OpenCodeSession>, OpenCodeError> {
        let value = self.send_json(reqwest::Method::GET, "/session", None).await?;
        let items = match value {
            Value::Array(items) => items,
            Value::Object(mut map) => map.remove("sessions").or_else(|| map.remove("data")).and_then(|v| v.as_array().cloned()).unwrap_or_default(),
            _ => return Err(OpenCodeError::InvalidResponse("expected session list".into())),
        };
        Ok(items.into_iter().map(parse_session).collect())
    }

    pub async fn create_session(&self, title: Option<&str>) -> Result<OpenCodeSession, OpenCodeError> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), json!(title));
        }
        let value = self.send_json(reqwest::Method::POST, "/session", Some(Value::Object(body))).await?;
        let session = parse_session(value.get("data").cloned().unwrap_or(value));
        if session.id.is_empty() {
            return Err(OpenCodeError::InvalidResponse("session response has no id".into()));
        }
        Ok(session)
    }

    pub async fn get_session(&self, id: &str) -> Result<OpenCodeSession, OpenCodeError> {
        validate_id(id)?;
        let value = self.send_json(reqwest::Method::GET, &format!("/session/{id}"), None).await?;
        Ok(parse_session(value))
    }

    pub async fn delete_session(&self, id: &str) -> Result<(), OpenCodeError> {
        validate_id(id)?;
        self.send_json(reqwest::Method::DELETE, &format!("/session/{id}"), None).await?;
        Ok(())
    }

    pub async fn abort_session(&self, id: &str) -> Result<(), OpenCodeError> {
        validate_id(id)?;
        self.send_json(reqwest::Method::POST, &format!("/session/{id}/abort"), Some(json!({}))).await?;
        Ok(())
    }

    pub async fn list_agents(&self) -> Result<Vec<OpenCodeAgent>, OpenCodeError> {
        let value = self.send_json(reqwest::Method::GET, "/agent", None).await?;
        let items = match value {
            Value::Array(items) => items,
            Value::Object(mut map) => map.remove("agents").or_else(|| map.remove("data")).and_then(|v| v.as_array().cloned()).unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items
            .into_iter()
            .filter_map(|item| {
                let name = item.get("name").and_then(|v| v.as_str())?.to_string();
                Some(OpenCodeAgent {
                    name,
                    description: item.get("description").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    mode: item.get("mode").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    raw: item,
                })
            })
            .collect())
    }

    pub async fn list_providers(&self) -> Result<OpenCodeProviders, OpenCodeError> {
        let value = self.send_json(reqwest::Method::GET, "/provider", None).await?;
        let raw_providers = value
            .get("providers")
            .and_then(|v| v.as_array())
            .cloned()
            .or_else(|| value.as_array().cloned())
            .unwrap_or_default();
        let mut providers = Vec::new();
        for item in raw_providers {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();
            if id.is_empty() {
                continue;
            }
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or(&id).to_string();
            let mut models = Vec::new();
            if let Some(map) = item.get("models").and_then(|v| v.as_object()) {
                for (model_id, model) in map {
                    let model_name = model.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
                    models.push(OpenCodeModelInfo { id: model_id.clone(), name: model_name });
                }
            } else if let Some(arr) = item.get("models").and_then(|v| v.as_array()) {
                for model in arr {
                    if let Some(model_id) = model.get("id").and_then(|v| v.as_str()) {
                        let model_name = model.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
                        models.push(OpenCodeModelInfo { id: model_id.to_string(), name: model_name });
                    }
                }
            }
            models.sort_by(|a, b| a.id.cmp(&b.id));
            providers.push(OpenCodeProviderInfo { id, name, models });
        }
        let default = value.get("default").and_then(parse_model_ref);
        Ok(OpenCodeProviders { providers, default })
    }

    pub async fn list_messages(&self, session_id: &str) -> Result<Vec<OpenCodeMessage>, OpenCodeError> {
        validate_id(session_id)?;
        let value = self.send_json(reqwest::Method::GET, &format!("/session/{session_id}/message"), None).await?;
        let items = match value {
            Value::Array(items) => items,
            Value::Object(mut map) => map.remove("messages").or_else(|| map.remove("data")).and_then(|v| v.as_array().cloned()).unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items.into_iter().map(parse_message).collect())
    }

    fn prompt_body(request: &OpenCodePromptRequest) -> Result<Value, OpenCodeError> {
        if request.text.trim().is_empty() {
            return Err(OpenCodeError::InvalidRequest("prompt text is empty".into()));
        }
        let mut body = json!({ "parts": [{ "type": "text", "text": request.text }] });
        if let Some(model) = &request.model {
            body["model"] = json!({ "providerID": model.provider_id, "modelID": model.model_id });
        }
        if let Some(agent) = &request.agent {
            body["agent"] = json!(agent);
        }
        if let Some(system) = &request.system {
            body["system"] = json!(system);
        }
        Ok(body)
    }

    /// Send a prompt and wait for the assistant response payload.
    pub async fn send_prompt(&self, session_id: &str, request: OpenCodePromptRequest) -> Result<Value, OpenCodeError> {
        validate_id(session_id)?;
        let body = Self::prompt_body(&request)?;
        let value = self
            .send_json(reqwest::Method::POST, &format!("/session/{session_id}/message"), Some(body))
            .await?;
        Ok(value)
    }

    /// Send a prompt asynchronously (server responds 204 immediately; progress
    /// arrives through [`OpenCodeClient::subscribe_events`]).
    pub async fn prompt_async(&self, session_id: &str, request: OpenCodePromptRequest) -> Result<(), OpenCodeError> {
        validate_id(session_id)?;
        let body = Self::prompt_body(&request)?;
        self.send_json(reqwest::Method::POST, &format!("/session/{session_id}/prompt_async"), Some(body))
            .await?;
        Ok(())
    }

    /// Subscribe to the server event stream (`GET /event`, SSE). The returned
    /// stream ends on cancellation.
    pub async fn subscribe_events(
        &self,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<OpenCodeEvent, OpenCodeError>>, OpenCodeError> {
        let response = self
            .client
            .get(self.url("/event"))
            .headers(self.headers.clone())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(|e| OpenCodeError::Network(e.to_string()))?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(OpenCodeError::Unauthorized("event stream rejected".into()));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(OpenCodeError::NotFound("/event not available on this server".into()));
        }
        if !status.is_success() {
            return Err(OpenCodeError::Http { status: status.as_u16(), message: "event stream failed".into() });
        }
        let stream = response.bytes_stream().eventsource();
        let (tx, rx) = mpsc::channel::<Result<OpenCodeEvent, OpenCodeError>>(256);
        let reader_cancel = cancel.clone();
        tokio::spawn(async move {
            let mut stream = Box::pin(stream);
            loop {
                tokio::select! {
                    _ = reader_cancel.cancelled() => break,
                    item = stream.next() => {
                        match item {
                            None => break,
                            Some(Err(err)) => {
                                let _ = tx.send(Err(OpenCodeError::Network(err.to_string()))).await;
                                break;
                            }
                            Some(Ok(event)) => {
                                let data = event.data.trim();
                                if data.is_empty() || data == "[DONE]" {
                                    continue;
                                }
                                match serde_json::from_str::<Value>(data) {
                                    Ok(raw) => {
                                        let event_type = raw
                                            .get("type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("unknown")
                                            .to_string();
                                        let properties = raw.get("properties").cloned().unwrap_or(Value::Null);
                                        let parsed = OpenCodeEvent { event_type, properties, raw };
                                        let _ = tx.send(Ok(parsed)).await;
                                    }
                                    Err(err) => {
                                        if tx
                                            .send(Err(OpenCodeError::InvalidResponse(format!(
                                                "invalid SSE event JSON: {err}"
                                            ))))
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        Ok(Box::pin(stream))
    }

    pub async fn subscribe_events_shared(&self, cancel: CancellationToken) -> Result<BoxStream<'static, Result<Value, OpenCodeError>>, OpenCodeError> {
        let events = self.subscribe_events(cancel).await?;
        Ok(Box::pin(events.map(|item| item.map(|e| e.raw))))
    }

    // ------------------------------------------------------------------
    // CLI helpers (fallback when no server is running)
    // ------------------------------------------------------------------

    /// Locate the `opencode` CLI in PATH and read its version.
    pub async fn detect_cli() -> Option<OpenCodeCliInfo> {
        let binary = find_in_path("opencode")?;
        let output = Command::new(&binary).arg("--version").output().await.ok()?;
        let version = String::from_utf8_lossy(&output.stdout).trim().lines().last().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Some(OpenCodeCliInfo { path: binary, version })
    }

    /// Run a one-shot prompt through the `opencode run` CLI in `working_dir`.
    /// Experimental fallback: the HTTP server + SDK surface is preferred.
    pub async fn run_cli_prompt(
        prompt: &str,
        working_dir: Option<&std::path::Path>,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<String, OpenCodeError> {
        if prompt.trim().is_empty() {
            return Err(OpenCodeError::InvalidRequest("prompt text is empty".into()));
        }
        let binary = find_in_path("opencode").ok_or_else(|| OpenCodeError::Unsupported("`opencode` CLI not found in PATH".into()))?;
        let mut command = Command::new(&binary);
        command.arg("run").arg(prompt).kill_on_drop(true);
        if let Some(dir) = working_dir {
            command.current_dir(dir);
        }
        let child = command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| OpenCodeError::Cli(format!("failed to spawn opencode: {e}")))?;
        let output_fut = child.wait_with_output();
        tokio::select! {
            _ = cancel.cancelled() => Err(OpenCodeError::Cancelled),
            res = tokio::time::timeout(timeout, output_fut) => match res {
                Err(_) => Err(OpenCodeError::Timeout(timeout.as_millis() as u64)),
                Ok(Err(e)) => Err(OpenCodeError::Cli(format!("opencode run failed: {e}"))),
                Ok(Ok(output)) => {
                    if !output.status.success() {
                        return Err(OpenCodeError::Cli(format!(
                            "opencode run exited with {}: {}",
                            output.status,
                            truncate(&String::from_utf8_lossy(&output.stderr))
                        )));
                    }
                    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
                }
            }
        }
    }
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .map(|e| e.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        if cfg!(windows) {
            for ext in &extensions {
                let candidate = dir.join(format!("{binary}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        } else {
            let candidate = dir.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_model_ref(value: &Value) -> Option<OpenCodeModelRef> {
    let provider_id = value
        .get("providerID")
        .or_else(|| value.get("providerId"))
        .or_else(|| value.get("provider"))
        .and_then(|v| v.as_str())?
        .to_string();
    let model_id = value
        .get("modelID")
        .or_else(|| value.get("modelId"))
        .or_else(|| value.get("model"))
        .and_then(|v| v.as_str())?
        .to_string();
    Some(OpenCodeModelRef { provider_id, model_id })
}

fn parse_session(value: Value) -> OpenCodeSession {
    let id = value
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let title = value
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let parent_id = value
        .get("parentID")
        .or_else(|| value.get("parentId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let updated_at = value
        .get("time")
        .and_then(|t| t.get("updated"))
        .or_else(|| value.get("updatedAt"))
        .and_then(|v| v.as_i64());
    OpenCodeSession { id, title, parent_id, updated_at, raw: value }
}

fn parse_message(value: Value) -> OpenCodeMessage {
    let info = value.get("info").cloned().unwrap_or_else(|| value.clone());
    let id = info
        .get("id")
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let role = info
        .get("role")
        .or_else(|| value.get("role"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let parts: Vec<Value> = value
        .get("parts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut texts = Vec::new();
    for part in &parts {
        if part.get("type").and_then(|v| v.as_str()) == Some("text") {
            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                texts.push(text.to_string());
            }
        }
    }
    if texts.is_empty() {
        if let Some(text) = value.get("content").and_then(|v| v.as_str()).or_else(|| info.get("content").and_then(|v| v.as_str())) {
            texts.push(text.to_string());
        }
    }
    OpenCodeMessage { id, role, text: texts.join("\n"), parts, raw: value }
}

fn truncate(text: &str) -> String {
    text.chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids_against_path_injection() {
        assert!(validate_id("ses_123-abc.x").is_ok());
        assert!(validate_id("../etc").is_err());
        assert!(validate_id("a/b").is_err());
        assert!(validate_id("a?b").is_err());
        assert!(validate_id("").is_err());
    }

    #[test]
    fn prompt_body_maps_fields() {
        let request = OpenCodePromptRequest {
            text: "Explain this repository".into(),
            model: Some(OpenCodeModelRef { provider_id: "anthropic".into(), model_id: "claude".into() }),
            agent: Some("build".into()),
            system: Some("be brief".into()),
        };
        let body = OpenCodeClient::prompt_body(&request).unwrap();
        assert_eq!(body["parts"][0]["text"], "Explain this repository");
        assert_eq!(body["model"]["providerID"], "anthropic");
        assert_eq!(body["model"]["modelID"], "claude");
        assert_eq!(body["agent"], "build");
        assert_eq!(body["system"], "be brief");
        assert!(OpenCodeClient::prompt_body(&OpenCodePromptRequest { text: "  ".into(), ..Default::default() }).is_err());
    }

    #[test]
    fn parses_session_and_message_shapes_tolerantly() {
        let s = parse_session(json!({ "id": "ses_1", "title": "Fix tests", "time": { "updated": 123 } }));
        assert_eq!(s.id, "ses_1");
        assert_eq!(s.updated_at, Some(123));
        let m = parse_message(json!({
            "info": { "id": "msg_1", "role": "assistant" },
            "parts": [ { "type": "text", "text": "Hello" }, { "type": "tool", "name": "bash" }, { "type": "text", "text": "world" } ]
        }));
        assert_eq!(m.role, "assistant");
        assert_eq!(m.text, "Hello\nworld");
    }
}