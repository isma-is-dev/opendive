use std::sync::Arc;
use std::time::Duration;

use companion_models::{ModelProvider, StreamEvent};
use companion_opencode::{
    OpenCodeAgent, OpenCodeClient, OpenCodeCredential, OpenCodeError, OpenCodeEvent,
    OpenCodeIntegration, OpenCodeMessage, OpenCodeModel, OpenCodeModelRef, OpenCodePromptRequest,
    OpenCodeProviders, OpenCodeSession,
};
pub use companion_opencode::{OpenCodeOAuthAttempt, OpenCodeOAuthStatus};
use companion_protocol::CompanionEvent;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::{Companion, RuntimeError, RuntimeResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeStatus {
    pub available: bool,
    #[serde(default)]
    pub blocked_by_offline: bool,
    pub base_url: Option<String>,
    pub detail: String,
    pub cli_version: Option<String>,
}

/// Linked OpenCode account data for Settings. Credentials carry metadata only
/// (id, label, active, kind); secret material never crosses this boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeAccounts {
    pub integrations: Vec<OpenCodeIntegration>,
    pub credentials: Vec<OpenCodeCredential>,
}

const OPENCODE_ACCOUNT_INTEGRATIONS: [&str; 2] = ["opencode", "opencode-go"];

fn validate_account_integration(integration_id: &str) -> RuntimeResult<&'static str> {
    match integration_id.trim() {
        "opencode" => Ok("opencode"),
        "opencode-go" => Ok("opencode-go"),
        other => Err(RuntimeError::Message(format!(
            "unsupported OpenCode integration '{other}'; expected opencode or opencode-go"
        ))),
    }
}

fn clean_label(label: Option<String>) -> Option<String> {
    label
        .map(|l| l.trim().chars().take(80).collect::<String>())
        .filter(|l| !l.is_empty())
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
    RuntimeError::Message(companion_security::redact_secrets_and_env(&format!(
        "OpenCode error: {err}"
    )))
}

impl Companion {
    fn restrict_opencode_transport(
        &self,
        client: OpenCodeClient,
    ) -> Result<OpenCodeClient, OpenCodeError> {
        if self.profile().forbids_remote_inference() {
            client.into_local_only()
        } else {
            Ok(client)
        }
    }

    pub async fn opencode_status(&self) -> OpenCodeStatus {
        let current = { self.opencode.lock().await.client.clone() };
        let connected = current.is_some();
        let candidate = current.unwrap_or_else(OpenCodeClient::from_env_with_auth);
        let candidate = match self.restrict_opencode_transport(candidate) {
            Ok(client) => client,
            Err(error) => {
                return OpenCodeStatus {
                    available: false,
                    blocked_by_offline: matches!(error, OpenCodeError::OfflineEndpoint),
                    base_url: None,
                    detail: error.to_string(),
                    cli_version: None,
                };
            }
        };
        if connected {
            let client = &candidate;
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
                        blocked_by_offline: false,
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
                        blocked_by_offline: false,
                        base_url: Some(client.base_url().to_string()),
                        detail: state.detail.clone(),
                        cli_version: state.cli_version.clone(),
                    };
                }
            }
        }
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
                    blocked_by_offline: false,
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
                    blocked_by_offline: false,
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
        let client = self.restrict_opencode_transport(client).map_err(map_err)?;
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
        // Keep chat/Live model discovery and inference on the same server
        // (custom URL/password or newly discovered local service).
        self.sync_opencode_provider(client.clone());
        self.refresh_opencode_models().await;
        self.events.publish(CompanionEvent::OpenCodeStatus {
            available: true,
            base_url: Some(base_url.clone()),
            detail: detail.clone(),
        });
        Ok(OpenCodeStatus {
            available: true,
            blocked_by_offline: false,
            base_url: Some(base_url),
            detail,
            cli_version,
        })
    }

    async fn opencode_client(&self) -> RuntimeResult<OpenCodeClient> {
        let existing = { self.opencode.lock().await.client.clone() };
        if let Some(client) = existing {
            return self.restrict_opencode_transport(client).map_err(map_err);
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
        let agent = request.agent.filter(|a| !a.trim().is_empty());
        // OpenCode V2 binds model and agent to the session, not the prompt body.
        if let Some(model) = &model {
            client
                .set_session_model(&request.session_id, model)
                .await
                .map_err(map_err)?;
        }
        if let Some(agent) = &agent {
            client
                .set_session_agent(&request.session_id, agent)
                .await
                .map_err(map_err)?;
        }
        let prompt = OpenCodePromptRequest {
            text: request.text,
            model,
            agent,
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

    /// Point the registered OpenCode model provider at the connected client
    /// so the chat/Live model picker and inference use the same service.
    pub(crate) fn sync_opencode_provider(&self, client: OpenCodeClient) {
        let provider: Arc<dyn ModelProvider> = Arc::new(companion_opencode::OpenCodeProvider::new(
            "opencode", client, true,
        ));
        let mut runtime = self.providers.write().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = runtime.handles.get_mut("opencode") {
            handle.provider = Some(provider);
            handle.error = None;
            handle.reachable = None;
        }
    }

    /// Refresh only the OpenCode model catalog from the currently connected
    /// OpenCode service (used after linking/switching accounts and OAuth).
    pub(crate) async fn refresh_opencode_models(&self) {
        let existing = { self.opencode.lock().await.client.clone() };
        // Use the connected service when available, otherwise discover the
        // local service without recursively calling opencode_connect.
        let client = existing.unwrap_or_else(OpenCodeClient::from_env_with_auth);
        let provider = companion_opencode::OpenCodeProvider::new("opencode", client.clone(), true);
        match tokio::time::timeout(Duration::from_secs(6), provider.list_models()).await {
            Ok(Ok(models)) => {
                // Keep the runtime provider pointed at the live service that
                // actually answered (its port can change between launches).
                self.sync_opencode_provider(client.clone());
                self.registry
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .merge_discovered("opencode", models);
                let mut runtime = self.providers.write().unwrap_or_else(|e| e.into_inner());
                if let Some(handle) = runtime.handles.get_mut("opencode") {
                    handle.reachable = Some(true);
                    handle.error = None;
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "OpenCode model refresh failed");
                let mut runtime = self.providers.write().unwrap_or_else(|e| e.into_inner());
                if let Some(handle) = runtime.handles.get_mut("opencode") {
                    handle.reachable = Some(false);
                    handle.error = Some(err.to_string());
                }
            }
            Err(_) => {}
        }
    }

    /// Authentication methods and linked accounts for OpenCode and OpenCode Go
    /// (credential metadata only, never secrets).
    pub async fn opencode_accounts(&self) -> RuntimeResult<OpenCodeAccounts> {
        let client = self.opencode_client().await?;
        let mut integrations = Vec::new();
        for integration_id in OPENCODE_ACCOUNT_INTEGRATIONS {
            integrations.push(
                client
                    .get_integration(integration_id)
                    .await
                    .map_err(map_err)?,
            );
        }
        let credentials = client
            .list_credentials()
            .await
            .map_err(map_err)?
            .into_iter()
            .filter(|c| OPENCODE_ACCOUNT_INTEGRATIONS.contains(&c.integration_id.as_str()))
            .collect();
        Ok(OpenCodeAccounts {
            integrations,
            credentials,
        })
    }

    /// Link OpenCode or OpenCode Go with an API key. The key is forwarded once
    /// to the loopback OpenCode service, stored by OpenCode and never saved in
    /// OpenDive's config or returned in errors.
    pub async fn opencode_connect_key(
        &self,
        integration_id: &str,
        key: &str,
        label: Option<String>,
    ) -> RuntimeResult<OpenCodeAccounts> {
        let integration_id = validate_account_integration(integration_id)?;
        let key = key.trim();
        if key.is_empty() {
            return Err(RuntimeError::Message("OpenCode API key is empty".into()));
        }
        if key.len() > 4096 {
            return Err(RuntimeError::Message("OpenCode API key is too long".into()));
        }
        let client = self.opencode_client().await?;
        client
            .connect_integration_key(integration_id, key, clean_label(label).as_deref())
            .await
            .map_err(map_err)?;
        self.refresh_opencode_models().await;
        self.opencode_accounts().await
    }

    async fn opencode_account_credential(
        &self,
        credential_id: &str,
    ) -> RuntimeResult<OpenCodeClient> {
        let client = self.opencode_client().await?;
        let credentials = client.list_credentials().await.map_err(map_err)?;
        let credential = credentials
            .iter()
            .find(|c| c.id == credential_id)
            .ok_or_else(|| RuntimeError::Message("OpenCode credential not found".into()))?;
        if !OPENCODE_ACCOUNT_INTEGRATIONS.contains(&credential.integration_id.as_str()) {
            return Err(RuntimeError::Message(
                "only OpenCode / OpenCode Go credentials can be managed here".into(),
            ));
        }
        Ok(client)
    }

    /// Switch the active credential used by OpenCode/OpenCode Go.
    pub async fn opencode_activate_credential(
        &self,
        credential_id: &str,
    ) -> RuntimeResult<OpenCodeAccounts> {
        let client = self.opencode_account_credential(credential_id).await?;
        client
            .activate_credential(credential_id)
            .await
            .map_err(map_err)?;
        self.refresh_opencode_models().await;
        self.opencode_accounts().await
    }

    /// Remove a stored OpenCode/OpenCode Go credential.
    pub async fn opencode_remove_credential(
        &self,
        credential_id: &str,
    ) -> RuntimeResult<OpenCodeAccounts> {
        let client = self.opencode_account_credential(credential_id).await?;
        client
            .delete_credential(credential_id)
            .await
            .map_err(map_err)?;
        self.refresh_opencode_models().await;
        self.opencode_accounts().await
    }

    /// Start the OpenCode account device sign-in (OAuth attempt).
    pub async fn opencode_start_oauth(
        &self,
        integration_id: &str,
        method_id: &str,
        label: Option<String>,
    ) -> RuntimeResult<OpenCodeOAuthAttempt> {
        if integration_id.trim() != "opencode" || method_id.trim() != "device" {
            return Err(RuntimeError::Message(
                "only OpenCode account sign-in (integration 'opencode', method 'device') is supported"
                    .into(),
            ));
        }
        let client = self.opencode_client().await?;
        client
            .start_integration_oauth("opencode", "device", clean_label(label).as_deref())
            .await
            .map_err(map_err)
    }

    /// Poll a device sign-in attempt; a completed attempt refreshes models.
    pub async fn opencode_oauth_status(
        &self,
        integration_id: &str,
        attempt_id: &str,
    ) -> RuntimeResult<OpenCodeOAuthStatus> {
        if integration_id.trim() != "opencode" {
            return Err(RuntimeError::Message(
                "only OpenCode account sign-in attempts are supported".into(),
            ));
        }
        let client = self.opencode_client().await?;
        let status = client
            .oauth_status("opencode", attempt_id)
            .await
            .map_err(map_err)?;
        if status.status == "complete" {
            self.refresh_opencode_models().await;
        }
        Ok(status)
    }

    pub async fn opencode_cancel_oauth(
        &self,
        integration_id: &str,
        attempt_id: &str,
    ) -> RuntimeResult<()> {
        if integration_id.trim() != "opencode" {
            return Err(RuntimeError::Message(
                "only OpenCode account sign-in attempts are supported".into(),
            ));
        }
        let client = self.opencode_client().await?;
        client
            .cancel_oauth("opencode", attempt_id)
            .await
            .map_err(map_err)?;
        Ok(())
    }
}

#[allow(dead_code)]
fn _unused(_: OpenCodeEvent, _: StreamEvent) {}
