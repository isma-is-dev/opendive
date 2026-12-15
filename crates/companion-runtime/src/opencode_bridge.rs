use std::time::Duration;

use companion_models::StreamEvent;
use companion_opencode::{
    OpenCodeAgent, OpenCodeClient, OpenCodeError, OpenCodeEvent, OpenCodeMessage, OpenCodeModel,
    OpenCodeModelRef, OpenCodePromptRequest, OpenCodeProviders, OpenCodeSession,
};
use companion_protocol::CompanionEvent;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::{Companion, RuntimeError, RuntimeResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeStatus {
    pub available: bool,
    pub base_url: Option<String>,
    pub detail: String,
    pub cli_version: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeConnectRequest {
    pub base_url: Option<String>,
    pub password: Option<String>,
    pub directory: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodePromptInput {
    pub session_id: String,
    pub text: String,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
    pub agent: Option<String>,
}

fn map_err(err: OpenCodeError) -> RuntimeError {
    RuntimeError::Message(format!("OpenCode error: {err}"))
}

impl Companion {
    pub async fn opencode_status(&self) -> OpenCodeStatus {
        let current = { self.opencode.lock().await.client.clone() };
        if let Some(client) = current {
            match tokio::time::timeout(Duration::from_secs(3), client.health()).await {
                Ok(Ok(health)) if health.healthy => {
                    let detail = format!(
                        "connected to {} (OpenCode {})",
                        client.base_url(),
                        health.version.clone().unwrap_or_else(|| "unknown".into())
                    );
                    let mut state = self.opencode.lock().await;
                    state.available = true;
                    state.detail = detail.clone();
                    return OpenCodeStatus {
                        available: true,
                        base_url: Some(client.base_url().to_string()),
                        detail,
                        cli_version: state.cli_version.clone(),
                    };
                }
                _ => {
                    let mut state = self.opencode.lock().await;
                    state.available = false;
                    state.detail = "OpenCode server is not responding".into();
                    return OpenCodeStatus {
                        available: false,
                        base_url: Some(client.base_url().to_string()),
                        detail: state.detail.clone(),
                        cli_version: state.cli_version.clone(),
                    };
                }
            }
        }
        let candidate = OpenCodeClient::from_env_with_auth();
        match tokio::time::timeout(Duration::from_secs(2), candidate.health()).await {
            Ok(Ok(health)) if health.healthy => {
                let detail = format!(
                    "reachable at {} (OpenCode {})",
                    candidate.base_url(),
                    health.version.clone().unwrap_or_else(|| "unknown".into())
                );
                let cli = OpenCodeClient::detect_cli()
                    .await
                    .map(|c| c.version.unwrap_or_default());
                OpenCodeStatus {
                    available: true,
                    base_url: Some(candidate.base_url().to_string()),
                    detail,
                    cli_version: cli,
                }
            }
            other => {
                let cli = OpenCodeClient::detect_cli().await;
                let cli_version = cli.as_ref().map(|c| c.version.clone().unwrap_or_default());
                let reason = match other {
                    Ok(Err(err)) => err.to_string(),
                    Err(_) => "timed out".into(),
                    _ => "unhealthy".into(),
                };
                let detail = match &cli {
                    Some(info) => format!(
                        "not reachable at {} ({reason}); CLI found at {} ({})",
                        candidate.base_url(),
                        info.path.display(),
                        info.version
                            .clone()
                            .unwrap_or_else(|| "unknown version".into())
                    ),
                    None => format!(
                        "not reachable at {} ({reason}); `opencode` CLI not found in PATH",
                        candidate.base_url()
                    ),
                };
                OpenCodeStatus {
                    available: false,
                    base_url: None,
                    detail,
                    cli_version,
                }
            }
        }
    }

    pub async fn opencode_connect(
        &self,
        request: OpenCodeConnectRequest,
    ) -> RuntimeResult<OpenCodeStatus> {
        let mut client = match request
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(url) => OpenCodeClient::new(url),
            None => OpenCodeClient::from_env_with_auth(),
        };
        if let Some(password) = request.password.as_deref().filter(|s| !s.is_empty()) {
            client = client.with_password(password);
        }
        if let Some(directory) = request
            .directory
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            client = client.with_directory(directory);
        }
        let health = tokio::time::timeout(Duration::from_secs(5), client.health())
            .await
            .map_err(|_| {
                RuntimeError::Message("OpenCode server did not respond within 5 seconds".into())
            })?
            .map_err(map_err)?;
        if !health.healthy {
            return Err("OpenCode server reported unhealthy".into());
        }
        let cli_version = OpenCodeClient::detect_cli()
            .await
            .map(|c| c.version.unwrap_or_default());
        let detail = format!(
            "connected to {} (OpenCode {})",
            client.base_url(),
            health.version.clone().unwrap_or_else(|| "unknown".into())
        );
        let base_url = client.base_url().to_string();
        {
            let mut state = self.opencode.lock().await;
            if let Some(cancel) = state.sse_cancel.take() {
                cancel.cancel();
            }
            state.client = Some(client.clone());
            state.base_url = Some(base_url.clone());
            state.available = true;
            state.detail = detail.clone();
            state.cli_version = cli_version.clone();
        }
        // Subscribe to events and forward them to the UI. Events are volatile:
        // on disconnect the stream ends and the UI reloads messages over HTTP.
        let sse_cancel = tokio_util::sync::CancellationToken::new();
        {
            let mut state = self.opencode.lock().await;
            state.sse_cancel = Some(sse_cancel.clone());
        }
        let bus = self.events.clone();
        match client.subscribe_events(sse_cancel.clone()).await {
            Ok(mut stream) => {
                let bus_status = bus.clone();
                let base_for_task = base_url.clone();
                tokio::spawn(async move {
                    loop {
                        match stream.next().await {
                            Some(Ok(event)) => {
                                let payload = event.raw.clone();
                                bus.publish(CompanionEvent::OpenCodeEvent { payload });
                                let _ = event;
                            }
                            Some(Err(err)) => {
                                bus_status.publish(CompanionEvent::OpenCodeStatus {
                                    available: false,
                                    base_url: Some(base_for_task.clone()),
                                    detail: format!("event stream ended: {err}"),
                                });
                                break;
                            }
                            None => break,
                        }
                    }
                });
            }
            Err(err) => {
                bus.publish(CompanionEvent::OpenCodeStatus {
                    available: false,
                    base_url: Some(base_url.clone()),
                    detail: format!("connected, but event stream failed: {err}"),
                });
            }
        }
        self.events.publish(CompanionEvent::OpenCodeStatus {
            available: true,
            base_url: Some(base_url.clone()),
            detail: detail.clone(),
        });
        Ok(OpenCodeStatus {
            available: true,
            base_url: Some(base_url),
            detail,
            cli_version,
        })
    }

    async fn opencode_client(&self) -> RuntimeResult<OpenCodeClient> {
        let existing = { self.opencode.lock().await.client.clone() };
        if let Some(client) = existing {
            return Ok(client);
        }
        self.opencode_connect(OpenCodeConnectRequest::default())
            .await?;
        self.opencode
            .lock()
            .await
            .client
            .clone()
            .ok_or_else(|| RuntimeError::Message("OpenCode client is not available".into()))
    }

    pub async fn opencode_sessions(&self) -> RuntimeResult<Vec<OpenCodeSession>> {
        let client = self.opencode_client().await?;
        tokio::time::timeout(Duration::from_secs(10), client.list_sessions())
            .await
            .map_err(|_| RuntimeError::Message("OpenCode request timed out".into()))?
            .map_err(map_err)
    }

    pub async fn opencode_create_session(
        &self,
        title: Option<String>,
    ) -> RuntimeResult<OpenCodeSession> {
        let client = self.opencode_client().await?;
        client
            .create_session(title.as_deref())
            .await
            .map_err(map_err)
    }

    pub async fn opencode_messages(&self, session_id: &str) -> RuntimeResult<Vec<OpenCodeMessage>> {
        let client = self.opencode_client().await?;
        client.list_messages(session_id).await.map_err(map_err)
    }

    pub async fn opencode_prompt(&self, request: OpenCodePromptInput) -> RuntimeResult<()> {
        let client = self.opencode_client().await?;
        let model = match (&request.provider_id, &request.model_id) {
            (Some(provider_id), Some(model_id))
                if !provider_id.trim().is_empty() && !model_id.trim().is_empty() =>
            {
                Some(OpenCodeModelRef {
                    provider_id: provider_id.clone(),
                    model_id: model_id.clone(),
                    variant: request.variant.clone().filter(|v| !v.trim().is_empty()),
                })
            }
            _ => None,
        };
        let prompt = OpenCodePromptRequest {
            text: request.text,
            model,
            agent: request.agent.filter(|a| !a.trim().is_empty()),
            delivery: None,
            resume: None,
            files: Vec::new(),
        };
        client
            .send_prompt(&request.session_id, prompt)
            .await
            .map_err(map_err)?;
        Ok(())
    }

    pub async fn opencode_interrupt(&self, session_id: &str) -> RuntimeResult<()> {
        let client = self.opencode_client().await?;
        client
            .interrupt_session(session_id, false)
            .await
            .map_err(map_err)?;
        Ok(())
    }

    pub async fn opencode_agents(&self) -> RuntimeResult<Vec<OpenCodeAgent>> {
        let client = self.opencode_client().await?;
        client.list_agents().await.map_err(map_err)
    }

    pub async fn opencode_models(&self) -> RuntimeResult<Vec<OpenCodeModel>> {
        let client = self.opencode_client().await?;
        client.list_models().await.map_err(map_err)
    }

    pub async fn opencode_providers(&self) -> RuntimeResult<OpenCodeProviders> {
        let client = self.opencode_client().await?;
        client.list_providers().await.map_err(map_err)
    }
}

#[allow(dead_code)]
fn _unused(_: OpenCodeEvent, _: StreamEvent) {}
