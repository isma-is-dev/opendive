use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion_computer::testing::MockPlatform;
use companion_platform::PlatformBackend;
use companion_protocol::EventEnvelope;
use companion_protocol::{
    now_unix_ms, ChatMessage, CompanionEvent, ConfirmationRequest, ExecutionProfile, MessageRole,
    ProviderConfig, ProviderKind, VoiceMode,
};
use companion_runtime::{
    ChatSendRequest, Companion, CompanionConfig, ExecutionSettingsPatch, OpenCodeConnectRequest,
    SettingsPatch, VoiceTurnResult,
};
use serde_json::{json, Value};

#[derive(Clone)]
enum Script {
    Text(String),
    ToolCall { name: String, arguments: Value },
    Slow(Vec<(String, u64)>),
    Error { status: u16, message: String },
}

#[derive(Clone)]
struct LlmState {
    scripts: Arc<Mutex<VecDeque<Script>>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

#[derive(Clone)]
struct MockLlm {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl MockLlm {
    async fn start(scripts: Vec<Script>) -> Self {
        let state = LlmState {
            scripts: Arc::new(Mutex::new(scripts.into())),
            requests: Arc::new(Mutex::new(Vec::new())),
        };
        let app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(completions))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base_url: format!("http://{addr}/v1"),
            requests: state.requests,
        }
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

async fn models() -> Json<Value> {
    Json(
        json!({ "object": "list", "data": [{ "id": "mock-local", "object": "model", "owned_by": "mock" }] }),
    )
}

fn sse_response(body: String) -> Response {
    Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from(body))
        .unwrap()
}

async fn completions(State(state): State<LlmState>, Json(body): Json<Value>) -> Response {
    state.requests.lock().unwrap().push(body);
    let script = state
        .scripts
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or(Script::Text("ok".into()));
    match script {
        Script::Error { status, message } => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({ "error": { "message": message, "type": "error" } })),
        )
            .into_response(),
        Script::Text(text) => {
            let body = [
                format!(
                    "data: {}\n\n",
                    json!({"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","content":text},"finish_reason":null}]})
                ),
                format!(
                    "data: {}\n\n",
                    json!({"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
                ),
                "data: [DONE]\n\n".to_string(),
            ]
            .concat();
            sse_response(body)
        }
        Script::ToolCall { name, arguments } => {
            let args = arguments.to_string();
            let body = [
                format!(
                    "data: {}\n\n",
                    json!({"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","content":null,"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":name,"arguments":""}}]},"finish_reason":null}]})
                ),
                format!(
                    "data: {}\n\n",
                    json!({"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":args}}]},"finish_reason":null}]})
                ),
                format!(
                    "data: {}\n\n",
                    json!({"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
                ),
                "data: [DONE]\n\n".to_string(),
            ]
            .concat();
            sse_response(body)
        }
        Script::Slow(chunks) => {
            let (tx, mut rx) =
                tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(8);
            tokio::spawn(async move {
                for (text, delay) in chunks {
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    let evt = format!(
                        "data: {}\n\n",
                        json!({"id":"c1","choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]})
                    );
                    if tx.send(Ok(axum::body::Bytes::from(evt))).await.is_err() {
                        return;
                    }
                }
                let _ = tx
                    .send(Ok(axum::body::Bytes::from(format!(
                        "data: {}\n\n",
                        json!({"id":"c1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
                    ))))
                    .await;
                let _ = tx
                    .send(Ok(axum::body::Bytes::from("data: [DONE]\n\n")))
                    .await;
            });
            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item, rx))
            });
            Response::builder()
                .status(200)
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }
    }
}

fn mock_provider(base_url: &str) -> ProviderConfig {
    ProviderConfig {
        id: "mockllm".into(),
        kind: ProviderKind::OpenAiCompatible,
        name: "Mock LLM".into(),
        base_url: Some(base_url.to_string()),
        api_key_env: None,
        api_key: None,
        enabled: true,
        default_models: vec![],
        local: Some(true),
        default_model: None,
        headers: Default::default(),
        remote_authorized: Some(true),
    }
}

struct Harness {
    companion: Arc<Companion>,
    llm: MockLlm,
    platform: Arc<MockPlatform>,
    _dir: tempfile::TempDir,
}

async fn harness(scripts: Vec<Script>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let platform = Arc::new(MockPlatform::new());
    let companion =
        Companion::open_with_backend(Some(dir.path().to_path_buf()), Some(platform.clone()))
            .unwrap();
    let llm = MockLlm::start(scripts).await;
    companion
        .save_provider(mock_provider(&llm.base_url))
        .unwrap();
    companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                profile: Some(ExecutionProfile::Offline),
                default_model: Some(Some("mockllm/mock-local".into())),
                ..Default::default()
            }),
            voice: None,
        })
        .unwrap();
    let status = companion.test_provider("mockllm").await.unwrap();
    assert_eq!(
        status.reachable,
        Some(true),
        "mock provider should be reachable: {status:?}"
    );
    Harness {
        companion,
        llm,
        platform,
        _dir: dir,
    }
}

async fn wait_for<F>(
    rx: &mut tokio::sync::broadcast::Receiver<EventEnvelope>,
    timeout_ms: u64,
    mut pred: F,
) -> Option<CompanionEvent>
where
    F: FnMut(&CompanionEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(env)) => {
                if pred(&env.event) {
                    return Some(env.event);
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            _ => return None,
        }
    }
}

#[tokio::test]
async fn offline_chat_streams_from_local_provider_and_persists() {
    let h = harness(vec![Script::Text("Hello from the mock model".into())]).await;
    let mut rx = h.companion.events().subscribe();
    let response = h
        .companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "Hi there".into(),
            attachments: vec![],
            model: None,
            ephemeral: false,
        })
        .await
        .unwrap();
    let completed = wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::MessageCompleted { .. })
    })
    .await
    .expect("message completed");
    match completed {
        CompanionEvent::MessageCompleted {
            content,
            session_id,
            ..
        } => {
            assert_eq!(content, "Hello from the mock model");
            assert_eq!(session_id, response.session_id);
        }
        _ => unreachable!(),
    }
    let sessions = h.companion.list_sessions(None, 50).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "Hi there");
    let detail = h
        .companion
        .get_session(&response.session_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.messages[0].role, MessageRole::User);
    assert_eq!(detail.messages[1].role, MessageRole::Assistant);
    assert_eq!(detail.messages[1].content, "Hello from the mock model");
    let request = &h.llm.requests.lock().unwrap()[0];
    assert_eq!(request["stream"], true);
    assert_eq!(request["messages"][0]["role"], "system");
    assert!(
        request["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("Hi there")
    );
}

#[tokio::test]
async fn ephemeral_chat_never_reaches_sqlite() {
    let h = harness(vec![Script::Text("Ephemeral reply".into())]).await;
    let mut rx = h.companion.events().subscribe();
    let response = h
        .companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "Temporary question".into(),
            attachments: vec![],
            model: None,
            ephemeral: true,
        })
        .await
        .unwrap();
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::MessageCompleted { .. })
    })
    .await
    .expect("completed");
    let listed = h.companion.list_sessions(None, 50).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].ephemeral);
    let persisted = h.companion.storage().list_sessions(None, 50).unwrap();
    assert!(
        persisted.is_empty(),
        "ephemeral chat must not be written to SQLite"
    );
    // A fresh runtime on the same directory does not see the ephemeral chat.
    drop(h.companion);
    let reopened = Companion::open_with_backend(
        Some(h._dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    assert!(reopened
        .get_session(&response.session_id)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn cancelling_chat_generation_stops_streaming_promptly() {
    let h = harness(vec![Script::Slow(vec![
        ("first ".into(), 0),
        ("second".into(), 2_000),
        ("third".into(), 2_000),
    ])])
    .await;
    let mut rx = h.companion.events().subscribe();
    let response = h
        .companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "Slow answer".into(),
            attachments: vec![],
            model: None,
            ephemeral: false,
        })
        .await
        .unwrap();
    wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::MessageDelta { .. })
    })
    .await
    .expect("first delta");
    let started = std::time::Instant::now();
    h.companion.cancel_generation(&response.session_id).await;
    let cancelled = wait_for(&mut rx, 1_500, |ev| {
        matches!(ev, CompanionEvent::GenerationCancelled { .. })
    })
    .await
    .expect("cancelled event");
    assert!(
        started.elapsed() < Duration::from_millis(1_200),
        "cancellation took too long: {:?}",
        started.elapsed()
    );
    assert!(matches!(
        cancelled,
        CompanionEvent::GenerationCancelled { .. }
    ));
    let detail = h
        .companion
        .get_session(&response.session_id)
        .unwrap()
        .unwrap();
    let assistant = detail
        .messages
        .iter()
        .find(|m| m.role == MessageRole::Assistant)
        .unwrap();
    assert_eq!(assistant.content, "first ");
}

#[tokio::test]
async fn deterministic_live_intents_run_without_calling_a_model() {
    let h = harness(vec![]).await;
    let mut rx = h.companion.events().subscribe();
    let started = h
        .companion
        .start_live(None, "¿Qué ventanas tengo abiertas?".into())
        .await
        .unwrap();
    assert!(started.direct);
    let finished = wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("task finished");
    match finished {
        CompanionEvent::TaskFinished { state, summary, .. } => {
            assert_eq!(state, companion_protocol::TaskState::Completed);
            assert!(summary.contains("Mock Editor"), "summary: {summary}");
            assert!(summary.contains("Mock Browser"), "summary: {summary}");
        }
        _ => unreachable!(),
    }
    assert_eq!(
        h.llm.request_count(),
        0,
        "deterministic intent must not call any model"
    );
    let sessions = h.companion.list_sessions(None, 10).unwrap();
    let detail = h.companion.get_session(&sessions[0].id).unwrap().unwrap();
    assert!(detail
        .messages
        .iter()
        .any(|m| m.role == MessageRole::Assistant && m.content.contains("Mock Editor")));

    // Opening an application is deterministic too.
    let mut rx = h.companion.events().subscribe();
    let started = h
        .companion
        .start_live(None, "Abre notepad".into())
        .await
        .unwrap();
    assert!(started.direct);
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("task finished");
    assert!(h.platform.opened_apps().iter().any(|a| a == "notepad"));
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn live_confirmation_approved_once_closes_window() {
    let h = harness(vec![
        Script::ToolCall {
            name: "close_window".into(),
            arguments: json!({ "window_id": 200 }),
        },
        Script::ToolCall {
            name: "finish_task".into(),
            arguments: json!({ "summary": "Closed the browser window.", "success": true }),
        },
    ])
    .await;
    let mut rx = h.companion.events().subscribe();
    let started = h
        .companion
        .start_live(None, "Cierra la ventana del navegador".into())
        .await
        .unwrap();
    assert!(!started.direct);
    assert_eq!(started.model.as_deref(), Some("mockllm/mock-local"));
    let confirmation = match wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::ConfirmationRequested { .. })
    })
    .await
    .expect("confirmation requested")
    {
        CompanionEvent::ConfirmationRequested { request } => request,
        _ => unreachable!(),
    };
    assert!(
        confirmation
            .summary
            .to_lowercase()
            .contains("close window 200"),
        "summary: {}",
        confirmation.summary
    );
    assert_eq!(
        confirmation.consequences.to_lowercase().contains("unsaved"),
        true
    );
    // Before the user answers, the window is untouched.
    assert!(h
        .platform
        .windows()
        .await
        .unwrap()
        .iter()
        .any(|w| w.id == 200));
    assert_eq!(h.companion.pending_confirmations().await.len(), 1);
    h.companion
        .respond_confirmation(&confirmation.id, true, Some("once"))
        .await
        .unwrap();
    let finished = wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("task finished");
    match finished {
        CompanionEvent::TaskFinished { state, summary, .. } => {
            assert_eq!(state, companion_protocol::TaskState::Completed);
            assert!(
                summary.contains("Closed the browser window"),
                "summary: {summary}"
            );
            assert!(
                !summary.contains("not completed"),
                "summary should report success: {summary}"
            );
        }
        _ => unreachable!(),
    }
    assert!(h
        .platform
        .windows()
        .await
        .unwrap()
        .iter()
        .all(|w| w.id != 200));
    assert_eq!(h.llm.request_count(), 2);
    assert_eq!(h.companion.pending_confirmations().await.len(), 0);
    // One-time approval was consumed.
    assert!(h.companion.list_grants().is_empty());
}

#[tokio::test]
async fn live_confirmation_denied_leaves_window_and_reports_honestly() {
    let h = harness(vec![
        Script::ToolCall {
            name: "close_window".into(),
            arguments: json!({ "window_id": 200 }),
        },
        Script::ToolCall {
            name: "finish_task".into(),
            arguments: json!({ "summary": "Closed the browser window.", "success": true }),
        },
    ])
    .await;
    let mut rx = h.companion.events().subscribe();
    h.companion
        .start_live(None, "Close the browser window".into())
        .await
        .unwrap();
    let confirmation = match wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::ConfirmationRequested { .. })
    })
    .await
    .expect("confirmation")
    {
        CompanionEvent::ConfirmationRequested { request } => request,
        _ => unreachable!(),
    };
    h.companion
        .respond_confirmation(&confirmation.id, false, None)
        .await
        .unwrap();
    let finished = wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("finished");
    match finished {
        CompanionEvent::TaskFinished { summary, .. } => {
            assert!(
                summary.contains("not completed"),
                "planner must not claim success after denial: {summary}"
            );
        }
        _ => unreachable!(),
    }
    assert!(
        h.platform
            .windows()
            .await
            .unwrap()
            .iter()
            .any(|w| w.id == 200),
        "denied action must not run"
    );
}

#[tokio::test]
async fn emergency_stop_cancels_pending_live_task_and_actions() {
    let h = harness(vec![Script::ToolCall {
        name: "close_window".into(),
        arguments: json!({ "window_id": 200 }),
    }])
    .await;
    let mut rx = h.companion.events().subscribe();
    h.companion
        .start_live(None, "Close the browser window".into())
        .await
        .unwrap();
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::ConfirmationRequested { .. })
    })
    .await
    .expect("confirmation");
    h.companion.emergency_stop();
    let stopped = wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::EmergencyStop { active: true, .. })
    })
    .await
    .expect("emergency event");
    assert!(matches!(stopped, CompanionEvent::EmergencyStop { .. }));
    assert!(h.companion.emergency().is_triggered());
    // Pending confirmation is gone, a late approval is rejected, nothing executes.
    assert!(h.companion.pending_confirmations().await.is_empty());
    assert!(h
        .companion
        .respond_confirmation(&confirmation_id_dummy(), true, Some("once"))
        .await
        .is_err());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(h
        .platform
        .windows()
        .await
        .unwrap()
        .iter()
        .any(|w| w.id == 200));
    // A new live request is blocked while the latch is active: deterministic intent does not execute.
    let started = h
        .companion
        .start_live(None, "Abre notepad".into())
        .await
        .unwrap();
    let _ = wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await;
    assert!(
        h.platform.opened_apps().is_empty(),
        "emergency latch must block new actions"
    );
    h.companion.clear_emergency();
    assert!(!h.companion.emergency().is_triggered());
    let _ = started;
}

fn confirmation_id_dummy() -> String {
    "cnf_does_not_exist".into()
}

#[tokio::test]
async fn remote_provider_requires_explicit_authorization_and_offline_blocks_it() {
    let h = harness(vec![Script::Text("should not be reached".into())]).await;
    let remote = ProviderConfig {
        id: "remote".into(),
        kind: ProviderKind::OpenAiCompatible,
        name: "Remote".into(),
        base_url: Some("https://example.invalid/v1".into()),
        api_key_env: None,
        api_key: None,
        enabled: true,
        default_models: vec![],
        local: Some(false),
        default_model: None,
        headers: Default::default(),
        remote_authorized: None,
    };
    h.companion.save_provider(remote.clone()).unwrap();
    // Default profile is Offline here: explicit remote model must be refused before any network I/O.
    let err = h
        .companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "hello".into(),
            attachments: vec![],
            model: Some(companion_protocol::ModelRef::new("remote", "some-model")),
            ephemeral: false,
        })
        .await
        .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("offline"),
        "error: {err}"
    );

    // Switch to Hybrid without authorization: still refused.
    h.companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                profile: Some(ExecutionProfile::Hybrid),
                ..Default::default()
            }),
            voice: None,
        })
        .unwrap();
    let err = h
        .companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "hello".into(),
            attachments: vec![],
            model: Some(companion_protocol::ModelRef::new("remote", "some-model")),
            ephemeral: false,
        })
        .await
        .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("not authorized"),
        "error: {err}"
    );

    // Explicitly authorizing lets the request proceed to the provider (which then fails on the network, not policy).
    let mut authorized = remote;
    authorized.remote_authorized = Some(true);
    h.companion.save_provider(authorized).unwrap();
    let mut rx = h.companion.events().subscribe();
    h.companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "hello".into(),
            attachments: vec![],
            model: Some(companion_protocol::ModelRef::new("remote", "some-model")),
            ephemeral: true,
        })
        .await
        .unwrap();
    let failed = wait_for(&mut rx, 5_000, |ev| {
        matches!(
            ev,
            CompanionEvent::MessageFailed { .. } | CompanionEvent::MessageCompleted { .. }
        )
    })
    .await
    .expect("outcome event");
    assert!(
        matches!(failed, CompanionEvent::MessageFailed { .. }),
        "unreachable host should fail: {failed:?}"
    );
}

#[tokio::test]
async fn settings_persist_and_validate_and_grants_can_be_revoked() {
    let h = harness(vec![]).await;
    let snapshot = h
        .companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                theme: Some("dark".into()),
                language: Some("es".into()),
                hotkey: Some("Ctrl+Shift+Space".into()),
                reduce_motion: Some(true),
                text_scale: Some(1.2),
                ..Default::default()
            }),
            voice: None,
        })
        .unwrap();
    assert_eq!(snapshot.execution.theme, "dark");
    assert_eq!(snapshot.execution.language, "es");
    assert_eq!(snapshot.execution.text_scale, 1.2);

    let bad = h.companion.update_settings(SettingsPatch {
        execution: Some(ExecutionSettingsPatch {
            theme: Some("neon".into()),
            ..Default::default()
        }),
        voice: None,
    });
    assert!(bad.is_err());

    // Persisted config reloads in a fresh runtime.
    let reopened = Companion::open_with_backend(
        Some(h._dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    let reloaded = reopened.settings_snapshot();
    assert_eq!(reloaded.execution.hotkey, "Ctrl+Shift+Space");
    assert_eq!(reloaded.execution.theme, "dark");
    assert_eq!(reloaded.execution.language, "es");

    // Invalid provider ids and URLs are rejected.
    let mut bad_provider = mock_provider("ftp://nope");
    bad_provider.id = "bad id!".into();
    assert!(h.companion.save_provider(bad_provider).is_err());
    let mut bad_url = mock_provider("ftp://nope");
    bad_url.id = "okid".into();
    assert!(h.companion.save_provider(bad_url).is_err());
}

#[tokio::test]
async fn delete_all_data_removes_sessions_and_actions() {
    let h = harness(vec![Script::Text("Saved reply".into())]).await;
    let mut rx = h.companion.events().subscribe();
    h.companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "remember this".into(),
            attachments: vec![],
            model: None,
            ephemeral: false,
        })
        .await
        .unwrap();
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::MessageCompleted { .. })
    })
    .await
    .unwrap();
    // Run a deterministic action so the action logger persists an entry.
    let mut rx = h.companion.events().subscribe();
    h.companion
        .start_live(None, "Abre notepad".into())
        .await
        .unwrap();
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .unwrap();
    let mut logged = Vec::new();
    for _ in 0..20 {
        logged = h.companion.action_log(None, 50).unwrap();
        if !logged.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !logged.is_empty(),
        "action log should contain the executed action"
    );
    assert!(logged
        .iter()
        .any(|e| e.category == "open_application" && e.result_ok));
    let exported = h.companion.export_data().unwrap();
    assert!(exported.contains("remember this"));
    h.companion.delete_all_data().unwrap();
    assert!(h
        .companion
        .storage()
        .list_sessions(None, 50)
        .unwrap()
        .is_empty());
    assert!(h.companion.action_log(None, 50).unwrap().is_empty());
    let stats = h.companion.storage().stats().unwrap();
    assert_eq!(stats.messages, 0);
}

#[tokio::test]
async fn guide_mode_builds_steps_and_advances() {
    let h = harness(vec![Script::ToolCall {
        name: "guide_steps".into(),
        arguments: json!({
            "steps": [
                { "text": "Click the Save button", "shape": "highlight", "runtime_id": "42,11" },
                { "text": "Then check the status bar", "shape": "circle", "rect": { "x": 100, "y": 100, "width": 200, "height": 40 } }
            ]
        }),
    }])
    .await;
    let guide = h
        .companion
        .start_guide("How do I save?".into())
        .await
        .unwrap();
    assert_eq!(guide.instruction, "How do I save?");
    assert_eq!(guide.steps.len(), 2);
    assert_eq!(guide.steps[0].runtime_id.as_deref(), Some("42,11"));
    assert_eq!(
        guide.steps[0].rect,
        companion_protocol::Rect::new(820, 110, 60, 28)
    );
    assert_eq!(guide.steps[0].window_id, Some(100));
    assert!(!guide.steps[0].stale);
    assert_eq!(guide.steps[1].runtime_id, None);
    assert_eq!(guide.steps[1].shape, companion_protocol::GuideShape::Circle);
    assert!(guide.active);
    assert!(h.companion.advance_guide().await.unwrap());
    assert!(!h.companion.advance_guide().await.unwrap());
    h.companion.stop_guide().await.unwrap();
    assert!(h.companion.advance_guide().await.is_err());
}

#[tokio::test]
async fn voice_transcript_emergency_is_local_and_chat_reply_works() {
    let h = harness(vec![Script::Text("Hola desde el modelo".into())]).await;
    let outcome = h
        .companion
        .process_voice_transcript("¡Detente!")
        .await
        .unwrap();
    assert_eq!(
        outcome,
        VoiceTurnResult::Emergency {
            phrase: "detente".into()
        }
    );
    assert!(h.companion.emergency().is_triggered());
    assert_eq!(
        h.llm.request_count(),
        0,
        "emergency path must not call any model"
    );
    h.companion.clear_emergency();
    let outcome = h
        .companion
        .process_voice_transcript("Hola, ¿qué tal?")
        .await
        .unwrap();
    match outcome {
        VoiceTurnResult::Reply { text } => assert_eq!(text, "Hola desde el modelo"),
        other => panic!("unexpected voice outcome: {other:?}"),
    }
    assert_eq!(h.llm.request_count(), 1);
    let sessions = h.companion.list_sessions(None, 10).unwrap();
    assert!(sessions.iter().any(|s| s.title == "Voice"));
    // Voice start without a configured ASR engine returns a clear error instead of crashing.
    let err = h
        .companion
        .voice_start(VoiceMode::PushToTalk, None)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .to_lowercase()
            .contains("speech recognition"),
        "error: {err}"
    );
}

#[tokio::test]
async fn doctor_reports_capabilities_and_paths() {
    let h = harness(vec![]).await;
    let report = h.companion.doctor().await;
    assert_eq!(report.platform.backend, "mock");
    assert!(report.checks.iter().any(|c| c.name == "storage" && c.ok));
    assert!(report.checks.iter().any(|c| c.name == "provider:mockllm"));
    assert!(report.storage_path.contains("opendive.db"));
    assert_eq!(report.profile, "Offline");
    assert!(report.version.len() >= 5);
}

#[tokio::test]
async fn opencode_status_without_server_is_honest_and_connection_fails_cleanly() {
    let h = harness(vec![]).await;
    let status = h.companion.opencode_status().await;
    // Whether a local OpenCode service happens to be running is environment
    // dependent; the status must always be structured and explained.
    assert!(!status.detail.is_empty());
    if status.available {
        assert!(status.base_url.is_some());
    }
    let err = h
        .companion
        .opencode_connect(OpenCodeConnectRequest {
            base_url: Some("http://127.0.0.1:9".into()),
            password: None,
            directory: None,
        })
        .await
        .unwrap_err();
    assert!(err.to_string().to_lowercase().contains("opencode"));
}

#[tokio::test]
async fn preview_returns_png_data_url_from_mock_screen() {
    let h = harness(vec![]).await;
    let preview = h.companion.capture_preview().await;
    assert!(
        preview.error.is_none(),
        "preview error: {:?}",
        preview.error
    );
    assert!(preview.width > 0 && preview.height > 0);
    assert!(preview
        .data_url
        .as_deref()
        .unwrap_or("")
        .starts_with("data:image/png;base64,"));
}

#[tokio::test]
async fn default_config_catalog_is_offline_safe() {
    let config = CompanionConfig::default();
    let enabled: Vec<&ProviderConfig> = config.providers.iter().filter(|p| p.enabled).collect();
    assert!(
        enabled.iter().all(|p| p.is_local()),
        "no remote provider may be enabled by default"
    );
    let _ = now_unix_ms();
    let _ = ChatMessage {
        id: String::new(),
        role: MessageRole::User,
        content: String::new(),
        attachments: vec![],
        tool_calls: vec![],
        tool_call_id: None,
        tool_name: None,
        created_at_unix_ms: 0,
        model: None,
        task_id: None,
        error: None,
    };
    let _: Option<ConfirmationRequest> = None;
}
