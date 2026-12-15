//! Local client for Hex (anomalyco/hex) dictation: the running app's
//! owner-only local API discovered from `local-api.json`.
//!
//! Flow (matches Hex's documented capture API and hex-client reference):
//! `POST /dictations {source, partials}` → `GET /dictations/{id}/partials`
//! (SSE `data: {stable, tentative}`) → heartbeat every 3 s →
//! `POST /dictations/{id}/finish` → `{transcript}` (or `/cancel`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HexStatus {
    pub available: bool,
    pub running: bool,
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub partials: bool,
    pub capture: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct HexCapabilities {
    pub capture: bool,
    pub partials: bool,
}

#[derive(Debug, Clone)]
pub struct HexEndpoint {
    pub base: String,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct HexCapture {
    pub id: u64,
    pub owner: String,
    pub endpoint: HexEndpoint,
}

fn support_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("HEX_APPLICATION_SUPPORT_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("hex"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Application Support/hex"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(data).join("hex"));
        } else if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/hex"));
        }
    }
    dirs
}

/// Discovery file for the running Hex app (honours `SEER_HEX` for tests).
pub fn discovery_candidates() -> Vec<PathBuf> {
    if let Some(path) = std::env::var_os("SEER_HEX") {
        return vec![PathBuf::from(path)];
    }
    support_dirs()
        .into_iter()
        .map(|d| d.join("local-api.json"))
        .collect()
}

pub fn discover_endpoint() -> Option<HexEndpoint> {
    for file in discovery_candidates() {
        if let Some(ep) = read_endpoint(&file) {
            return Some(ep);
        }
    }
    None
}

pub fn read_endpoint(file: &Path) -> Option<HexEndpoint> {
    let text = std::fs::read_to_string(file).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let port = value.get("port")?.as_u64()?;
    let token = value.get("token")?.as_str()?.to_string();
    Some(HexEndpoint {
        base: format!("http://127.0.0.1:{port}"),
        token,
    })
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{program}.exe"),
            format!("{program}.com"),
            format!("{program}.cmd"),
            program.to_string(),
        ]
    } else {
        vec![program.to_string()]
    };
    for dir in std::env::split_paths(&path) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate the Hex CLI (`%APPDATA%\hex\bin\hex.com` on Windows, or `hex` in PATH).
pub fn cli_path() -> Option<PathBuf> {
    for dir in support_dirs() {
        for name in ["hex.com", "hex.exe", "hex"] {
            let candidate = dir.join("bin").join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    find_in_path("hex")
}

/// Version recorded by Hex's installer (`current-version`).
pub fn installed_version() -> Option<String> {
    for dir in support_dirs() {
        if let Ok(v) = std::fs::read_to_string(dir.join("current-version")) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

pub fn is_installed() -> bool {
    discover_endpoint().is_some() || installed_version().is_some() || cli_path().is_some()
}

/// Transcription model selected in Hex's settings (Hex 3.x requires
/// `?model=<id>` on `POST /transcriptions`). Returns None when unknown.
pub fn selected_model() -> Option<String> {
    for dir in support_dirs() {
        let Ok(text) = std::fs::read_to_string(dir.join("settings.json")) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(model) = value
            .get("transcription")
            .and_then(|t| t.get("model"))
            .and_then(|m| m.as_str())
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            return Some(model.to_string());
        }
    }
    None
}

fn client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub async fn capabilities(endpoint: &HexEndpoint) -> Option<HexCapabilities> {
    let response = client(Duration::from_secs(3))
        .get(format!("{}/capabilities", endpoint.base))
        .bearer_auth(&endpoint.token)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value: Value = response.json().await.ok()?;
    Some(HexCapabilities {
        capture: value
            .get("serviceCapture")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        partials: value
            .get("dictationPartials")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    })
}

pub async fn status() -> HexStatus {
    let installed_version = installed_version();
    let installed = is_installed();
    let endpoint = discover_endpoint();
    let Some(endpoint) = endpoint else {
        return HexStatus {
            available: false,
            running: false,
            installed,
            version: installed_version.clone(),
            model: None,
            partials: false,
            capture: false,
            detail: if installed {
                "Hex is installed but not running — OpenDive starts it automatically when you dictate.".into()
            } else {
                "Hex isn't installed. Get it at https://anoma.ly/hex/ to enable local dictation."
                    .into()
            },
        };
    };
    match capabilities(&endpoint).await {
        Some(caps) => {
            let version = installed_version;
            let detail = match &version {
                Some(v) => format!("Hex {v} is running"),
                None => "Hex is running".to_string(),
            };
            HexStatus {
                available: true,
                running: true,
                installed: true,
                version,
                model: selected_model(),
                partials: caps.partials,
                capture: caps.capture,
                detail,
            }
        }
        None => HexStatus {
            available: false,
            running: false,
            installed,
            version: installed_version,
            model: None,
            partials: false,
            capture: false,
            detail: "Hex's local API did not answer (is Hex still starting?)".into(),
        },
    }
}

/// Ask the installed Hex to open in the background (`hex start`). Returns the
/// spawned command; callers poll for `local-api.json`.
pub fn launch_installed() -> Result<(), String> {
    let Some(cli) = cli_path() else {
        return Err("Hex isn't installed. Get it at https://anoma.ly/hex/".into());
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let mut cmd = std::process::Command::new(&cli);
        cmd.arg("start")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.creation_flags(DETACHED_PROCESS);
        cmd.spawn()
            .map_err(|e| format!("Could not start Hex: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(&cli)
            .arg("start")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start Hex: {e}"))?;
        Ok(())
    }
}

fn refusal(value: &Value, status: u16) -> String {
    value
        .get("code")
        .and_then(|c| c.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("Hex refused the request (HTTP {status})"))
}

pub async fn start_capture(endpoint: &HexEndpoint, source: &str) -> Result<HexCapture, String> {
    let response = client(Duration::from_secs(10))
        .post(format!("{}/dictations", endpoint.base))
        .bearer_auth(&endpoint.token)
        .json(&json!({ "source": source, "partials": true }))
        .send()
        .await
        .map_err(|e| format!("Hex is not reachable: {e}"))?;
    let status = response.status();
    let value: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let code = refusal(&value, status.as_u16());
        return Err(match code.as_str() {
            "dictation-busy" => "Hex is already recording".to_string(),
            "service-capture-unavailable" | "service-capture-busy" => {
                "Hex is still loading its speech model — try again in a moment".to_string()
            }
            other => format!("Hex couldn't start recording: {other}"),
        });
    }
    let id = value
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "Hex returned an unexpected reply (no capture id)".to_string())?;
    let owner = value
        .get("ownerToken")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Hex returned an unexpected reply (no owner token)".to_string())?
        .to_string();
    Ok(HexCapture {
        id,
        owner,
        endpoint: endpoint.clone(),
    })
}

pub async fn heartbeat(endpoint: &HexEndpoint, capture: &HexCapture) -> Result<(), String> {
    let response = client(Duration::from_secs(4))
        .post(format!(
            "{}/dictations/{}/heartbeat",
            endpoint.base, capture.id
        ))
        .bearer_auth(&endpoint.token)
        .header("x-hex-dictation-token", &capture.owner)
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        let value: Value = response.json().await.unwrap_or(Value::Null);
        Err(refusal(&value, 0))
    }
}

pub async fn finish_capture(
    endpoint: &HexEndpoint,
    capture: &HexCapture,
) -> Result<String, String> {
    let response = client(Duration::from_secs(130))
        .post(format!(
            "{}/dictations/{}/finish",
            endpoint.base, capture.id
        ))
        .bearer_auth(&endpoint.token)
        .header("x-hex-dictation-token", &capture.owner)
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| format!("Hex didn't answer while finishing: {e}"))?;
    let status = response.status();
    let value: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let code = refusal(&value, status.as_u16());
        return Err(match code.as_str() {
            "dictation-not-active" | "dictation-not-found" => "Hex stopped the recording".into(),
            "cancelled" => "Hex cancelled the recording".into(),
            "capture-discarded" | "microphone-lost" => "Hex lost the recording".into(),
            other => format!("Hex couldn't finish: {other}"),
        });
    }
    Ok(value
        .get("transcript")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string())
}

pub async fn cancel_capture(endpoint: &HexEndpoint, capture: &HexCapture) {
    let _ = client(Duration::from_secs(4))
        .post(format!(
            "{}/dictations/{}/cancel",
            endpoint.base, capture.id
        ))
        .bearer_auth(&endpoint.token)
        .header("x-hex-dictation-token", &capture.owner)
        .json(&json!({}))
        .send()
        .await;
}

/// Stream partial transcripts to `tx` (stable + tentative text) until the
/// stream closes or `cancel` fires.
pub async fn stream_partials(
    endpoint: HexEndpoint,
    capture: HexCapture,
    cancel: CancellationToken,
    tx: mpsc::Sender<String>,
) {
    let response = client(Duration::from_secs(300))
        .get(format!(
            "{}/dictations/{}/partials",
            endpoint.base, capture.id
        ))
        .bearer_auth(&endpoint.token)
        .header("x-hex-dictation-token", &capture.owner)
        .send()
        .await;
    let Ok(response) = response else { return };
    if !response.status().is_success() {
        return;
    }
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut last = String::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            item = stream.next() => match item {
                None => break,
                Some(Err(_)) => break,
                Some(Ok(chunk)) => {
                    buffer.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(idx) = buffer.find('\n') {
                        let line = buffer[..idx].trim_end_matches('\r').to_string();
                        buffer.drain(..=idx);
                        let Some(data) = line.strip_prefix("data:") else { continue };
                        let Ok(value) = serde_json::from_str::<Value>(data.trim()) else { continue };
                        let Some(stable) = value.get("stable").and_then(|v| v.as_str()) else { continue };
                        let tentative = value.get("tentative").and_then(|v| v.as_str()).unwrap_or("");
                        let text = format!("{stable}{tentative}");
                        if text != last {
                            last = text.clone();
                            if tx.send(text).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            },
        }
    }
}
