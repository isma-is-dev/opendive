//! Client for the OpenCode **V2** HTTP + SSE API, used by Companion's Code Mode.
//!
//! OpenCode v2.4+ serves `/api/...` endpoints (the V1 `/session`, `/event`
//! routes are a different API and are not the primary surface here). This
//! client was written against the public OpenAPI spec (`openapi.json`, 215
//! operations) and verified CLI v2.4.1 behaviour documented in
//! `docs/research/opencode.md`:
//!
//! - health: `GET /api/info`
//! - sessions: `GET/POST /api/session`, `GET/DELETE /api/session/{id}`
//! - prompts: `POST /api/session/{id}/prompt` (queued; progress via events)
//! - messages: `GET /api/session/{id}/message`
//! - interrupt: `POST /api/session/{id}/interrupt?resume=true|false`
//! - agents: `GET /api/agent`; models: `GET /api/model`; providers: `GET /api/provider`
//! - events: `GET /api/event` (SSE `data: {"id","type","data",...}`)
//! - auth: HTTP Basic, username always `opencode`, password from
//!   `OPENCODE_PASSWORD` or the local service registration file.
//!
//! Responses are decoded tolerantly (`{data: ...}` wrappers or bare values).
//! The client also includes helpers to discover a running local service and a
//! one-shot `opencode run` CLI fallback.

pub mod provider;
pub use provider::OpenCodeProvider;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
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
/// V2 always uses the fixed Basic-auth username.
pub const BASIC_USERNAME: &str = "opencode";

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
    #[error("Offline only checks OpenCode on this machine. Use localhost, 127.0.0.1, or [::1].")]
    OfflineEndpoint,
    #[error("cancelled")]
    Cancelled,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("CLI error: {0}")]
    Cli(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeEndpoint {
    pub url: String,
    pub password: Option<String>,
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
    pub id: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeModel {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default)]
    pub name: String,
    /// True when the model has zero input price in OpenCode's catalog.
    pub free: bool,
    #[serde(default)]
    pub variants: Vec<String>,
    #[serde(default)]
    pub capabilities: Value,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeIntegrationMethod {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub method_type: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeIntegrationConnection {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeIntegration {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub methods: Vec<OpenCodeIntegrationMethod>,
    #[serde(default)]
    pub connections: Vec<OpenCodeIntegrationConnection>,
}

/// Credential metadata only. Secret material (key, access/refresh tokens) is
/// deliberately never parsed into this type and never sent to the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeCredential {
    pub id: String,
    pub integration_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAttemptTime {
    #[serde(default)]
    pub created: Option<u64>,
    #[serde(default)]
    pub expires: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeOAuthAttempt {
    pub attempt_id: String,
    pub url: String,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub time: Option<OpenCodeAttemptTime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeOAuthStatus {
    pub status: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub time: Option<OpenCodeAttemptTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeModelRef {
    #[serde(alias = "providerID", alias = "providerId")]
    pub provider_id: String,
    #[serde(alias = "modelID", alias = "modelId")]
    pub model_id: String,
    #[serde(default)]
    pub variant: Option<String>,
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
    /// Steering (`steer`, default) is delivered before the next model call;
    /// `queue` waits until current work finishes.
    #[serde(default)]
    pub delivery: Option<String>,
    #[serde(default)]
    pub resume: Option<bool>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeEvent {
    #[serde(rename = "type")]
    pub event_type: String,
    /// V2 payload: `{"id","type","data",...}`. For compatibility with V1-style
    /// payloads the `properties` field is also exposed (data first).
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub raw: Value,
}

impl OpenCodeEvent {
    /// Session id associated with the event when the payload carries one.
    pub fn session_id(&self) -> Option<&str> {
        self.data
            .get("sessionID")
            .or_else(|| self.data.get("sessionId"))
            .or_else(|| self.data.get("info").and_then(|i| i.get("sessionID")))
            .and_then(|v| v.as_str())
    }

    /// True for session text delta events (`session.text.delta`).
    pub fn text_delta(&self) -> Option<&str> {
        if self.event_type == "session.text.delta" {
            self.data.get("delta").and_then(|v| v.as_str())
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeCliInfo {
    pub path: PathBuf,
    pub version: Option<String>,
}

fn validate_id(id: &str) -> Result<(), OpenCodeError> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || id.contains("..")
    {
        return Err(OpenCodeError::InvalidRequest(format!(
            "invalid OpenCode identifier: '{id}'"
        )));
    }
    Ok(())
}

/// Extract the inner `data` value from a V2 wrapper (`{data: ...}`) while
/// tolerating bare arrays/objects.
fn unwrap_data(value: Value) -> Value {
    match &value {
        Value::Object(map)
            if map.contains_key("data")
                && (map.len() == 1
                    || map.contains_key("cursor")
                    || map.contains_key("location")) =>
        {
            map.get("data").cloned().unwrap_or(Value::Null)
        }
        _ => value,
    }
}

#[derive(Clone)]
pub struct OpenCodeClient {
    base_url: String,
    client: reqwest::Client,
    headers: HeaderMap,
    timeout: Duration,
    local_only: bool,
    directory: Option<String>,
    password: Option<String>,
}

impl OpenCodeClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url,
            client,
            headers: HeaderMap::new(),
            timeout: Duration::from_secs(30),
            local_only: false,
            directory: None,
            password: None,
        }
    }

    /// Keep a configured client on the loopback interface. Do not send an
    /// HTTP request until the caller asks, or follow redirects after one.
    pub fn into_local_only(mut self) -> Result<Self, OpenCodeError> {
        if self.local_only {
            return Ok(self);
        }
        let url =
            reqwest::Url::parse(&self.base_url).map_err(|_| OpenCodeError::OfflineEndpoint)?;
        if !matches!(url.scheme(), "http" | "https")
            || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(OpenCodeError::OfflineEndpoint);
        }
        self.client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(
                "localhost",
                &[
                    SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                ],
            )
            .build()
            .map_err(|_| OpenCodeError::Network("could not initialize local HTTP client".into()))?;
        self.base_url = url.as_str().trim_end_matches('/').to_string();
        self.local_only = true;
        Ok(self)
    }

    pub fn from_env() -> Self {
        let url =
            std::env::var("OPENCODE_SERVER_URL").unwrap_or_else(|_| DEFAULT_SERVER_URL.to_string());
        Self::new(url)
    }

    /// Set the V2 Basic-auth password (username is always `opencode`).
    pub fn with_password(mut self, password: impl AsRef<str>) -> Self {
        self.password = Some(password.as_ref().to_string());
        self.apply_basic_auth(BASIC_USERNAME, password.as_ref());
        self
    }

    /// Compatibility helper for generic Basic auth. V2 servers expect username
    /// `opencode`; prefer [`OpenCodeClient::with_password`].
    pub fn with_basic_auth(self, username: impl AsRef<str>, password: Option<&str>) -> Self {
        let mut client = self;
        let raw = match password {
            Some(pass) => format!("{}:{}", username.as_ref(), pass),
            None => format!("{}:", username.as_ref()),
        };
        client.apply_basic_auth_raw(&raw);
        client.password = password.map(|p| p.to_string());
        client
    }

    fn apply_basic_auth(&mut self, username: &str, password: &str) {
        self.apply_basic_auth_raw(&format!("{username}:{password}"));
    }

    fn apply_basic_auth_raw(&mut self, raw: &str) {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
        if let Ok(value) = HeaderValue::from_str(&format!("Basic {encoded}")) {
            self.headers.insert(AUTHORIZATION, value);
        }
    }

    /// Build a client from `OPENCODE_SERVER_URL` + `OPENCODE_PASSWORD`
    /// (legacy `OPENCODE_SERVER_PASSWORD` / `OPENCODE_SERVER_USERNAME` accepted),
    /// falling back to local service discovery.
    pub fn from_env_with_auth() -> Self {
        if let Ok(url) = std::env::var("OPENCODE_SERVER_URL") {
            if !url.trim().is_empty() {
                let mut client = Self::new(url);
                if let Ok(password) = std::env::var("OPENCODE_PASSWORD")
                    .or_else(|_| std::env::var("OPENCODE_SERVER_PASSWORD"))
                {
                    if !password.is_empty() {
                        let username = std::env::var("OPENCODE_SERVER_USERNAME")
                            .unwrap_or_else(|_| BASIC_USERNAME.to_string());
                        client = client.with_basic_auth(username, Some(&password));
                    }
                }
                return client;
            }
        }
        if let Some(endpoint) = Self::discover() {
            let mut client = Self::new(endpoint.url);
            if let Some(password) = endpoint.password {
                client = client.with_password(password);
            }
            return client;
        }
        let mut client = Self::from_env();
        if let Ok(password) = std::env::var("OPENCODE_PASSWORD") {
            if !password.is_empty() {
                client = client.with_password(password);
            }
        }
        client
    }

    /// Candidate service registration files used by OpenCode's background
    /// service (see research doc: `<state>/opencode/service.json`).
    pub fn service_file_candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        if let Some(state_dir) = std::env::var_os("XDG_STATE_HOME") {
            let state_dir = PathBuf::from(state_dir).join("opencode");
            out.push(state_dir.join("service-local.json"));
            out.push(state_dir.join("service.json"));
        }
        if let Some(home) = &home {
            out.push(
                home.join(".local")
                    .join("state")
                    .join("opencode")
                    .join("service-local.json"),
            );
            out.push(
                home.join(".local")
                    .join("state")
                    .join("opencode")
                    .join("service.json"),
            );
            out.push(home.join(".config").join("opencode").join("service.json"));
        }
        if let Some(config) = std::env::var_os("OPENCODE_CONFIG_DIR") {
            out.push(PathBuf::from(config).join("service.json"));
        }
        out
    }

    /// Discover a running local OpenCode service from registration files.
    pub fn discover() -> Option<OpenCodeEndpoint> {
        Self::discover_from_paths(&Self::service_file_candidates())
    }

    pub fn discover_from_paths(paths: &[PathBuf]) -> Option<OpenCodeEndpoint> {
        for path in paths {
            if let Ok(content) = std::fs::read_to_string(path) {
                if let Ok(value) = serde_json::from_str::<Value>(&content) {
                    if let Some(endpoint) = endpoint_from_value(&value) {
                        return Some(endpoint);
                    }
                }
            }
        }
        None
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

    /// Scope location-based operations to a working directory
    /// (`location[directory]` query parameter in V2).
    pub fn with_directory(mut self, directory: impl Into<String>) -> Self {
        self.directory = Some(directory.into());
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn server_url(&self) -> String {
        self.base_url.clone()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn with_location(&self, path: &str) -> String {
        match &self.directory {
            Some(dir) => {
                let sep = if path.contains('?') { '&' } else { '?' };
                let encoded = percent_encode(dir);
                format!("{path}{sep}location%5Bdirectory%5D={encoded}")
            }
            None => path.to_string(),
        }
    }

    async fn send_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, OpenCodeError> {
        let mut request = self
            .client
            .request(method.clone(), self.url(path))
            .headers(self.headers.clone());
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
            return Err(OpenCodeError::Unauthorized(truncate(
                &String::from_utf8_lossy(&bytes),
            )));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(OpenCodeError::NotFound(format!(
                "{method} {path}: {}",
                truncate(&String::from_utf8_lossy(&bytes))
            )));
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

    /// Health probe: `GET /api/info` (V2), falling back to V1 `/global/health`,
    /// `/app` and `/config` for older servers.
    pub async fn health(&self) -> Result<OpenCodeHealth, OpenCodeError> {
        for path in ["/api/info", "/global/health", "/app", "/config"] {
            match self.send_json(reqwest::Method::GET, path, None).await {
                Ok(raw) => {
                    let healthy = raw.get("healthy").and_then(|v| v.as_bool()).unwrap_or(true);
                    let version = raw
                        .get("version")
                        .or_else(|| raw.get("info").and_then(|i| i.get("version")))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    return Ok(OpenCodeHealth {
                        healthy,
                        version,
                        raw,
                    });
                }
                Err(OpenCodeError::NotFound(_)) | Err(OpenCodeError::InvalidResponse(_)) => {
                    continue
                }
                Err(other) => return Err(other),
            }
        }
        Ok(OpenCodeHealth {
            healthy: false,
            version: None,
            raw: Value::Null,
        })
    }

    pub async fn list_sessions(&self) -> Result<Vec<OpenCodeSession>, OpenCodeError> {
        let path = self.with_location("/api/session?limit=100&order=desc");
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let items = match inner {
            Value::Array(items) => items,
            Value::Object(mut map) => map
                .remove("items")
                .or_else(|| map.remove("sessions"))
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => {
                return Err(OpenCodeError::InvalidResponse(
                    "expected session list".into(),
                ))
            }
        };
        Ok(items.into_iter().map(parse_session).collect())
    }

    pub async fn create_session(
        &self,
        title: Option<&str>,
    ) -> Result<OpenCodeSession, OpenCodeError> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), json!(title));
        }
        if let Some(dir) = &self.directory {
            body.insert("location".into(), json!({ "directory": dir }));
        }
        self.post_session(body).await
    }

    /// Create a temporary session for plain model inference through OpenCode:
    /// the requested model is bound at session creation (V2 ignores per-prompt
    /// model overrides) and every OpenCode tool is denied so the remote model
    /// can never run shell/file/browser tools outside OpenDive's permission
    /// engine. The session's own system prompt and tool list are therefore
    /// inert; only text generation happens.
    pub async fn create_prompt_session(
        &self,
        title: Option<&str>,
        model: &OpenCodeModelRef,
    ) -> Result<OpenCodeSession, OpenCodeError> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), json!(title));
        }
        if let Some(dir) = &self.directory {
            body.insert("location".into(), json!({ "directory": dir }));
        }
        let mut model_ref = json!({
            "id": model.model_id,
            "providerID": model.provider_id,
        });
        if let Some(variant) = &model.variant {
            model_ref["variant"] = json!(variant);
        }
        body.insert("model".into(), model_ref);
        body.insert(
            "permissions".into(),
            json!([{ "action": "*", "resource": "*", "effect": "deny" }]),
        );
        self.post_session(body).await
    }

    async fn post_session(
        &self,
        body: serde_json::Map<String, Value>,
    ) -> Result<OpenCodeSession, OpenCodeError> {
        let value = self
            .send_json(
                reqwest::Method::POST,
                "/api/session",
                Some(Value::Object(body)),
            )
            .await?;
        let inner = unwrap_data(value);
        let session = parse_session(inner.get("data").cloned().unwrap_or(inner));
        if session.id.is_empty() {
            return Err(OpenCodeError::InvalidResponse(
                "session response has no id".into(),
            ));
        }
        Ok(session)
    }

    pub async fn get_session(&self, id: &str) -> Result<OpenCodeSession, OpenCodeError> {
        validate_id(id)?;
        let path = self.with_location(&format!("/api/session/{id}"));
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        Ok(parse_session(unwrap_data(value)))
    }

    pub async fn delete_session(&self, id: &str) -> Result<(), OpenCodeError> {
        validate_id(id)?;
        self.send_json(reqwest::Method::DELETE, &format!("/api/session/{id}"), None)
            .await?;
        Ok(())
    }

    /// Interrupt the running agent in a session. `resume=true` continues
    /// pending steer input; use false for a hard stop.
    pub async fn interrupt_session(&self, id: &str, resume: bool) -> Result<bool, OpenCodeError> {
        validate_id(id)?;
        let value = self
            .send_json(
                reqwest::Method::POST,
                &format!("/api/session/{id}/interrupt?resume={resume}"),
                Some(json!({})),
            )
            .await?;
        Ok(value
            .get("interrupted")
            .or_else(|| value.get("data").and_then(|d| d.get("interrupted")))
            .and_then(|v| v.as_bool())
            .unwrap_or(false))
    }

    /// Backwards-compatible alias for a hard interrupt.
    pub async fn abort_session(&self, id: &str) -> Result<(), OpenCodeError> {
        self.interrupt_session(id, false).await.map(|_| ())
    }

    pub async fn list_agents(&self) -> Result<Vec<OpenCodeAgent>, OpenCodeError> {
        let path = self.with_location("/api/agent");
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let items = match inner {
            Value::Array(items) => items,
            Value::Object(mut map) => map
                .remove("agents")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items
            .into_iter()
            .filter_map(|item| {
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let name = item
                    .get("name")
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())?
                    .to_string();
                Some(OpenCodeAgent {
                    name,
                    id,
                    description: item
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    mode: item
                        .get("mode")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    raw: item,
                })
            })
            .collect())
    }

    /// Machine-readable model catalog (`GET /api/model`). Free models are
    /// `opencode` / `opencode-go` entries with zero input price.
    pub async fn list_models(&self) -> Result<Vec<OpenCodeModel>, OpenCodeError> {
        let path = self.with_location("/api/model");
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let items = match inner {
            Value::Array(items) => items,
            Value::Object(mut map) => map
                .remove("models")
                .or_else(|| map.remove("items"))
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items.into_iter().filter_map(parse_model).collect())
    }

    pub async fn list_providers(&self) -> Result<OpenCodeProviders, OpenCodeError> {
        let path = self.with_location("/api/provider");
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let raw_providers = inner
            .get("providers")
            .and_then(|v| v.as_array())
            .cloned()
            .or_else(|| inner.as_array().cloned())
            .unwrap_or_default();
        let mut providers: Vec<OpenCodeProviderInfo> = Vec::new();
        let mut by_id: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for item in raw_providers {
            let id = item
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if id.is_empty() {
                continue;
            }
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let mut models = Vec::new();
            if let Some(map) = item.get("models").and_then(|v| v.as_object()) {
                for (model_id, model) in map {
                    let model_name = model
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    models.push(OpenCodeModelInfo {
                        id: model_id.clone(),
                        name: model_name,
                    });
                }
            } else if let Some(arr) = item.get("models").and_then(|v| v.as_array()) {
                for model in arr {
                    if let Some(model_id) = model
                        .get("id")
                        .or_else(|| model.get("modelID"))
                        .and_then(|v| v.as_str())
                    {
                        let model_name = model
                            .get("name")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        models.push(OpenCodeModelInfo {
                            id: model_id.to_string(),
                            name: model_name,
                        });
                    }
                }
            }
            let index = providers.len();
            by_id.insert(id.clone(), index);
            providers.push(OpenCodeProviderInfo { id, name, models });
        }
        // V2 keeps models in a separate catalog endpoint.
        if providers.iter().all(|p| p.models.is_empty()) {
            if let Ok(models) = self.list_models().await {
                for model in models {
                    let entry = if let Some(index) = by_id.get(&model.provider_id) {
                        &mut providers[*index]
                    } else {
                        let index = providers.len();
                        by_id.insert(model.provider_id.clone(), index);
                        providers.push(OpenCodeProviderInfo {
                            id: model.provider_id.clone(),
                            name: model.provider_id.clone(),
                            models: Vec::new(),
                        });
                        &mut providers[index]
                    };
                    entry.models.push(OpenCodeModelInfo {
                        id: model.model_id,
                        name: Some(model.name),
                    });
                }
            }
        }
        for provider in &mut providers {
            provider.models.sort_by(|a, b| a.id.cmp(&b.id));
        }
        let default = inner.get("default").and_then(parse_model_ref);
        Ok(OpenCodeProviders { providers, default })
    }

    /// Read one integration (authentication methods and linked connections),
    /// e.g. `opencode` (OpenCode account) or `opencode-go` (OpenCode Go).
    pub async fn get_integration(
        &self,
        integration_id: &str,
    ) -> Result<OpenCodeIntegration, OpenCodeError> {
        validate_id(integration_id)?;
        let path = self.with_location(&format!("/api/integration/{integration_id}"));
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        serde_json::from_value(inner).map_err(|e| {
            OpenCodeError::InvalidResponse(format!("invalid OpenCode integration: {e}"))
        })
    }

    /// Link an integration with an API key (`POST /api/integration/{id}/connect/key`).
    /// The key is sent only to the loopback OpenCode service, which stores it
    /// in its own credential store; it is never persisted or logged by OpenDive.
    pub async fn connect_integration_key(
        &self,
        integration_id: &str,
        key: &str,
        label: Option<&str>,
    ) -> Result<(), OpenCodeError> {
        validate_id(integration_id)?;
        let key = key.trim();
        if key.is_empty() {
            return Err(OpenCodeError::InvalidRequest(
                "OpenCode API key is empty".into(),
            ));
        }
        let mut body = json!({ "key": key });
        if let Some(label) = label.map(str::trim).filter(|s| !s.is_empty()) {
            body["label"] = json!(label);
        }
        let path = self.with_location(&format!("/api/integration/{integration_id}/connect/key"));
        self.send_json(reqwest::Method::POST, &path, Some(body))
            .await?;
        Ok(())
    }

    /// Metadata for all stored credentials (never includes secret values).
    pub async fn list_credentials(&self) -> Result<Vec<OpenCodeCredential>, OpenCodeError> {
        let path = self.with_location("/api/credential");
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let items = match inner {
            Value::Array(items) => items,
            Value::Object(mut map) => map
                .remove("credentials")
                .or_else(|| map.remove("items"))
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items.iter().filter_map(parse_credential).collect())
    }

    pub async fn activate_credential(&self, credential_id: &str) -> Result<(), OpenCodeError> {
        validate_id(credential_id)?;
        let path = self.with_location(&format!("/api/credential/{credential_id}/activate"));
        self.send_json(reqwest::Method::POST, &path, None).await?;
        Ok(())
    }

    pub async fn delete_credential(&self, credential_id: &str) -> Result<(), OpenCodeError> {
        validate_id(credential_id)?;
        let path = self.with_location(&format!("/api/credential/{credential_id}"));
        self.send_json(reqwest::Method::DELETE, &path, None).await?;
        Ok(())
    }

    /// Start an OAuth/device connection attempt
    /// (`POST /api/integration/{id}/connect/oauth`).
    pub async fn start_integration_oauth(
        &self,
        integration_id: &str,
        method_id: &str,
        label: Option<&str>,
    ) -> Result<OpenCodeOAuthAttempt, OpenCodeError> {
        validate_id(integration_id)?;
        validate_id(method_id)?;
        let mut body = json!({ "methodID": method_id });
        if let Some(label) = label.map(str::trim).filter(|s| !s.is_empty()) {
            body["label"] = json!(label);
        }
        let path = self.with_location(&format!("/api/integration/{integration_id}/connect/oauth"));
        let value = self
            .send_json(reqwest::Method::POST, &path, Some(body))
            .await?;
        let inner = unwrap_data(value);
        let attempt_id = inner
            .get("attemptID")
            .or_else(|| inner.get("attemptId"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                OpenCodeError::InvalidResponse("OAuth attempt is missing attemptID".into())
            })?;
        let url = inner
            .get("url")
            .and_then(|v| v.as_str())
            .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
            .ok_or_else(|| {
                OpenCodeError::InvalidResponse("OAuth attempt is missing a valid url".into())
            })?;
        let time = inner
            .get("time")
            .and_then(|t| serde_json::from_value(t.clone()).ok());
        Ok(OpenCodeOAuthAttempt {
            attempt_id: attempt_id.to_string(),
            url: url.to_string(),
            instructions: inner
                .get("instructions")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            mode: inner
                .get("mode")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            time,
        })
    }

    pub async fn oauth_status(
        &self,
        integration_id: &str,
        attempt_id: &str,
    ) -> Result<OpenCodeOAuthStatus, OpenCodeError> {
        validate_id(integration_id)?;
        validate_id(attempt_id)?;
        let path = self.with_location(&format!(
            "/api/integration/{integration_id}/connect/oauth/{attempt_id}"
        ));
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let status = inner
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let message = inner
            .get("message")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let time = inner
            .get("time")
            .and_then(|t| serde_json::from_value(t.clone()).ok());
        Ok(OpenCodeOAuthStatus {
            status,
            message,
            time,
        })
    }

    pub async fn cancel_oauth(
        &self,
        integration_id: &str,
        attempt_id: &str,
    ) -> Result<(), OpenCodeError> {
        validate_id(integration_id)?;
        validate_id(attempt_id)?;
        let path = self.with_location(&format!(
            "/api/integration/{integration_id}/connect/oauth/{attempt_id}"
        ));
        self.send_json(reqwest::Method::DELETE, &path, None).await?;
        Ok(())
    }

    pub async fn list_messages(
        &self,
        session_id: &str,
    ) -> Result<Vec<OpenCodeMessage>, OpenCodeError> {
        validate_id(session_id)?;
        let path = self.with_location(&format!(
            "/api/session/{session_id}/message?limit=200&order=asc"
        ));
        let value = self.send_json(reqwest::Method::GET, &path, None).await?;
        let inner = unwrap_data(value);
        let items = match inner {
            Value::Array(items) => items,
            Value::Object(mut map) => map
                .remove("messages")
                .or_else(|| map.remove("items"))
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items.into_iter().map(parse_message).collect())
    }

    fn prompt_body(&self, request: &OpenCodePromptRequest) -> Result<Value, OpenCodeError> {
        if request.text.trim().is_empty() {
            return Err(OpenCodeError::InvalidRequest("prompt text is empty".into()));
        }
        let mut body = json!({ "text": request.text });
        if let Some(model) = &request.model {
            // V2 Model.Ref is `{id, providerID, variant?}`.
            let mut model_ref = json!({ "id": model.model_id, "providerID": model.provider_id });
            if let Some(variant) = &model.variant {
                model_ref["variant"] = json!(variant);
            }
            body["model"] = model_ref;
        }
        if let Some(agent) = &request.agent {
            body["agent"] = json!(agent);
        }
        if let Some(delivery) = &request.delivery {
            body["delivery"] = json!(delivery);
        }
        if let Some(resume) = request.resume {
            body["resume"] = json!(resume);
        }
        if !request.files.is_empty() {
            body["files"] = json!(request.files);
        }
        Ok(body)
    }

    /// Switch the model the session uses from its next model call on
    /// (`POST /api/session/{id}/model`). OpenCode V2 binds the model to the
    /// session; the prompt body alone does not change it.
    pub async fn set_session_model(
        &self,
        session_id: &str,
        model: &OpenCodeModelRef,
    ) -> Result<(), OpenCodeError> {
        validate_id(session_id)?;
        validate_id(&model.provider_id)?;
        validate_id(&model.model_id)?;
        let mut model_ref = json!({ "id": model.model_id, "providerID": model.provider_id });
        if let Some(variant) = &model.variant {
            model_ref["variant"] = json!(variant);
        }
        let path = self.with_location(&format!("/api/session/{session_id}/model"));
        self.send_json(
            reqwest::Method::POST,
            &path,
            Some(json!({ "model": model_ref })),
        )
        .await?;
        Ok(())
    }

    /// Switch the agent the session uses from its next model call on
    /// (`POST /api/session/{id}/agent`).
    pub async fn set_session_agent(
        &self,
        session_id: &str,
        agent: &str,
    ) -> Result<(), OpenCodeError> {
        validate_id(session_id)?;
        let agent = agent.trim();
        if agent.is_empty() {
            return Err(OpenCodeError::InvalidRequest("agent id is empty".into()));
        }
        let path = self.with_location(&format!("/api/session/{session_id}/agent"));
        self.send_json(
            reqwest::Method::POST,
            &path,
            Some(json!({ "agent": agent })),
        )
        .await?;
        Ok(())
    }

    /// Queue a prompt in the session (`POST /api/session/{id}/prompt`).
    /// Returns once queued; subscribe to events for model output.
    pub async fn send_prompt(
        &self,
        session_id: &str,
        request: OpenCodePromptRequest,
    ) -> Result<Value, OpenCodeError> {
        validate_id(session_id)?;
        let body = self.prompt_body(&request)?;
        let path = self.with_location(&format!("/api/session/{session_id}/prompt"));
        self.send_json(reqwest::Method::POST, &path, Some(body))
            .await
    }

    /// Alias matching the V2 operation name.
    pub async fn prompt(
        &self,
        session_id: &str,
        request: OpenCodePromptRequest,
    ) -> Result<Value, OpenCodeError> {
        self.send_prompt(session_id, request).await
    }

    /// Wait until the session agent stops running (experimental V2 endpoint).
    pub async fn wait_session(&self, session_id: &str) -> Result<(), OpenCodeError> {
        validate_id(session_id)?;
        let path = self.with_location(&format!("/api/experimental/session/{session_id}/wait"));
        self.send_json(reqwest::Method::POST, &path, Some(json!({})))
            .await?;
        Ok(())
    }

    /// Subscribe to `GET /api/event` (SSE). The stream ends on cancellation or
    /// disconnect. Events are volatile: on reconnect, resynchronise with HTTP
    /// reads (see research doc).
    pub async fn subscribe_events(
        &self,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<OpenCodeEvent, OpenCodeError>>, OpenCodeError> {
        let response = self
            .client
            .get(self.url("/api/event"))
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
            return Err(OpenCodeError::NotFound(
                "/api/event not available on this server".into(),
            ));
        }
        if !status.is_success() {
            return Err(OpenCodeError::Http {
                status: status.as_u16(),
                message: "event stream failed".into(),
            });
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
                                            .unwrap_or(if event.event.is_empty() { "unknown" } else { event.event.as_str() })
                                            .to_string();
                                        let payload = raw
                                            .get("data")
                                            .cloned()
                                            .or_else(|| raw.get("properties").cloned())
                                            .unwrap_or(Value::Null);
                                        let parsed = OpenCodeEvent { event_type, data: payload, raw };
                                        if tx.send(Ok(parsed)).await.is_err() {
                                            break;
                                        }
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

    // ------------------------------------------------------------------
    // CLI helpers (fallback when no server is running)
    // ------------------------------------------------------------------

    pub async fn detect_cli() -> Option<OpenCodeCliInfo> {
        let binary = find_in_path("opencode")?;
        let output = Command::new(&binary).arg("--version").output().await.ok()?;
        let version = String::from_utf8_lossy(&output.stdout)
            .trim()
            .lines()
            .last()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Some(OpenCodeCliInfo {
            path: binary,
            version,
        })
    }

    /// Run a one-shot prompt through `opencode run --format default` in
    /// `working_dir`. Experimental fallback; the HTTP server is preferred.
    pub async fn run_cli_prompt(
        prompt: &str,
        working_dir: Option<&Path>,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<String, OpenCodeError> {
        if prompt.trim().is_empty() {
            return Err(OpenCodeError::InvalidRequest("prompt text is empty".into()));
        }
        let binary = find_in_path("opencode")
            .ok_or_else(|| OpenCodeError::Unsupported("`opencode` CLI not found in PATH".into()))?;
        let mut command = Command::new(&binary);
        command
            .arg("run")
            .arg("--format")
            .arg("default")
            .arg(prompt)
            .kill_on_drop(true);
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

fn endpoint_from_value(value: &Value) -> Option<OpenCodeEndpoint> {
    let url = value
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            let host = value
                .get("hostname")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1");
            let host = match host {
                "0.0.0.0" | "localhost" => "127.0.0.1",
                other => other,
            };
            let port = value.get("port").and_then(|v| v.as_u64())?;
            Some(format!("http://{host}:{port}"))
        })?;
    let password = value
        .get("password")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Some(OpenCodeEndpoint {
        url: url.trim_end_matches('/').to_string(),
        password,
    })
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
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
        .or_else(|| value.get("id"))
        .or_else(|| value.get("model"))
        .and_then(|v| v.as_str())?
        .to_string();
    let variant = value
        .get("variant")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Some(OpenCodeModelRef {
        provider_id,
        model_id,
        variant,
    })
}

/// Parse credential metadata, intentionally dropping every secret field
/// (`value.key`, `value.access`, `value.refresh`, `value.metadata`).
fn parse_credential(value: &Value) -> Option<OpenCodeCredential> {
    let id = value.get("id").and_then(|v| v.as_str())?.to_string();
    let integration_id = value
        .get("integrationID")
        .or_else(|| value.get("integrationId"))
        .and_then(|v| v.as_str())?
        .to_string();
    let label = value
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let active = value
        .get("active")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let kind = value
        .get("value")
        .and_then(|v| v.get("type"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some(OpenCodeCredential {
        id,
        integration_id,
        label,
        active,
        kind,
    })
}

fn parse_model(value: Value) -> Option<OpenCodeModel> {
    let provider_id = value
        .get("providerID")
        .or_else(|| value.get("providerId"))
        .and_then(|v| v.as_str())?
        .to_string();
    let id_field = value.get("id").and_then(|v| v.as_str());
    let model_id = value
        .get("modelID")
        .or_else(|| value.get("modelId"))
        .and_then(|v| v.as_str())
        .or(id_field)
        .unwrap_or_default()
        .to_string();
    if model_id.is_empty() {
        return None;
    }
    let name = value
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&model_id)
        .to_string();
    let free = match value.get("cost") {
        Some(Value::Array(costs)) if !costs.is_empty() => costs
            .iter()
            .all(|c| c.get("input").and_then(|v| v.as_f64()).unwrap_or(1.0) == 0.0),
        _ => {
            (provider_id == "opencode" || provider_id == "opencode-go")
                && model_id.ends_with("-free")
        }
    };
    let variants = value
        .get("variants")
        .and_then(|v| match v {
            Value::Array(items) => Some(
                items
                    .iter()
                    .filter_map(|i| i.as_str().map(|s| s.to_string()))
                    .collect::<Vec<_>>(),
            ),
            Value::Object(map) => Some(map.keys().cloned().collect::<Vec<_>>()),
            _ => None,
        })
        .unwrap_or_default();
    let capabilities = value.get("capabilities").cloned().unwrap_or(Value::Null);
    Some(OpenCodeModel {
        provider_id,
        model_id,
        name,
        free,
        variants,
        capabilities,
        raw: value,
    })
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
        .or_else(|| value.get("updated"))
        .and_then(|v| v.as_i64());
    OpenCodeSession {
        id,
        title,
        parent_id,
        updated_at,
        raw: value,
    }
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
        .or_else(|| value.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    // V1/message parts live under `parts`; V2 assistant messages return a
    // `content` array (reasoning + text blocks). Accept both shapes so Code
    // Mode shows assistant replies from live V2 servers.
    let parts: Vec<Value> = value
        .get("parts")
        .and_then(|v| v.as_array())
        .cloned()
        .or_else(|| value.get("content").and_then(|v| v.as_array()).cloned())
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
        if let Some(text) = value
            .get("content")
            .and_then(|v| v.as_str())
            .or_else(|| value.get("text").and_then(|v| v.as_str()))
            .or_else(|| info.get("content").and_then(|v| v.as_str()))
            .or_else(|| info.get("text").and_then(|v| v.as_str()))
        {
            texts.push(text.to_string());
        }
    }
    OpenCodeMessage {
        id,
        role,
        text: texts.join("\n"),
        parts,
        raw: value,
    }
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
    fn prompt_body_maps_v2_fields() {
        let client = OpenCodeClient::new("http://127.0.0.1:1");
        let request = OpenCodePromptRequest {
            text: "Explain this repository".into(),
            model: Some(OpenCodeModelRef {
                provider_id: "anthropic".into(),
                model_id: "claude".into(),
                variant: Some("max".into()),
            }),
            agent: Some("build".into()),
            delivery: Some("queue".into()),
            resume: Some(true),
            files: vec!["src/main.rs".into()],
        };
        let body = client.prompt_body(&request).unwrap();
        assert_eq!(body["text"], "Explain this repository");
        assert_eq!(body["model"]["id"], "claude");
        assert_eq!(body["model"]["providerID"], "anthropic");
        assert_eq!(body["model"]["variant"], "max");
        assert_eq!(body["agent"], "build");
        assert_eq!(body["delivery"], "queue");
        assert_eq!(body["resume"], true);
        assert_eq!(body["files"][0], "src/main.rs");
        assert!(client
            .prompt_body(&OpenCodePromptRequest {
                text: "  ".into(),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn parses_sessions_models_and_messages_tolerantly() {
        let s = parse_session(
            json!({ "id": "ses_1", "title": "Fix tests", "time": { "updated": 123 } }),
        );
        assert_eq!(s.id, "ses_1");
        assert_eq!(s.updated_at, Some(123));

        let m = parse_model(json!({
            "id": "deepseek-free", "modelID": "deepseek-free", "providerID": "opencode",
            "name": "DeepSeek Free", "cost": [{ "input": 0, "output": 0 }], "variants": ["low", "high", "max"]
        }))
        .unwrap();
        assert!(m.free);
        assert_eq!(m.variants, vec!["low", "high", "max"]);

        let msg = parse_message(json!({
            "info": { "id": "msg_1", "role": "assistant" },
            "parts": [ { "type": "text", "text": "Hello" }, { "type": "tool", "name": "bash" }, { "type": "text", "text": "world" } ]
        }));
        assert_eq!(msg.role, "assistant");
        assert_eq!(msg.text, "Hello\nworld");

        let v2_user = parse_message(json!({ "type": "user", "id": "msg_2", "text": "Do it" }));
        assert_eq!(v2_user.role, "user");
        assert_eq!(v2_user.text, "Do it");
        let v2_assistant = parse_message(json!({
            "type": "assistant",
            "id": "msg_3",
            "content": [
                { "type": "reasoning", "text": "thinking..." },
                { "type": "text", "text": "Done" },
                { "type": "text", "text": "Verified" }
            ]
        }));
        assert_eq!(v2_assistant.role, "assistant");
        assert_eq!(v2_assistant.text, "Done\nVerified");
    }

    #[test]
    fn discovers_service_registration_files() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("service-local.json");
        let regular = dir.path().join("service.json");
        std::fs::write(&local, "{ not json").unwrap();
        std::fs::write(
            &regular,
            json!({ "url": "http://127.0.0.1:28894/", "password": "secret" }).to_string(),
        )
        .unwrap();
        let endpoint = OpenCodeClient::discover_from_paths(&[local, regular]).unwrap();
        assert_eq!(endpoint.url, "http://127.0.0.1:28894");
        assert_eq!(endpoint.password.as_deref(), Some("secret"));
        let dir2 = tempfile::tempdir().unwrap();
        let config = dir2.path().join("service.json");
        std::fs::write(
            &config,
            json!({ "hostname": "0.0.0.0", "port": 49374, "password": "pw" }).to_string(),
        )
        .unwrap();
        let endpoint = OpenCodeClient::discover_from_paths(&[config]).unwrap();
        assert_eq!(endpoint.url, "http://127.0.0.1:49374");
    }

    #[test]
    fn wraps_data_and_parses_v2_events() {
        assert_eq!(
            unwrap_data(json!({ "data": { "id": "ses_1" } }))["id"],
            "ses_1"
        );
        assert_eq!(
            unwrap_data(json!({ "data": [1, 2], "cursor": null })),
            json!([1, 2])
        );
        let event = OpenCodeEvent {
            event_type: "session.text.delta".into(),
            data: json!({ "sessionID": "ses_1", "delta": "Hi" }),
            raw: Value::Null,
        };
        assert_eq!(event.session_id(), Some("ses_1"));
        assert_eq!(event.text_delta(), Some("Hi"));
    }

    #[test]
    fn credential_metadata_never_contains_secret_material() {
        let raw = json!({
            "id": "cred_1",
            "integrationID": "opencode-go",
            "label": "Go",
            "active": true,
            "value": {
                "type": "key",
                "key": "sk-super-secret",
                "metadata": { "token": "secret-token" }
            }
        });
        let cred = parse_credential(&raw).unwrap();
        assert_eq!(cred.integration_id, "opencode-go");
        assert_eq!(cred.kind.as_deref(), Some("key"));
        assert!(cred.active);
        let serialized = serde_json::to_string(&cred).unwrap();
        assert!(!serialized.contains("sk-super-secret"));
        assert!(!serialized.contains("secret-token"));
        assert!(!serialized.contains("\"value\""));
    }

    #[test]
    fn parses_integration_methods_and_connections() {
        let integration: OpenCodeIntegration = serde_json::from_value(json!({
            "id": "opencode",
            "name": "OpenCode",
            "methods": [
                { "type": "key", "label": "API key" },
                { "id": "device", "type": "oauth", "label": "OpenCode account" },
                { "type": "env", "names": ["OPENCODE_API_KEY"] }
            ],
            "connections": [
                { "type": "credential", "id": "cred_1", "label": "Go", "method": "key" }
            ]
        }))
        .unwrap();
        assert_eq!(integration.methods.len(), 3);
        assert_eq!(integration.methods[1].id.as_deref(), Some("device"));
        assert_eq!(integration.methods[1].method_type, "oauth");
        assert_eq!(integration.connections[0].label, "Go");
    }
}
