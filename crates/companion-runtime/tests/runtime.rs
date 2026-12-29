use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use companion_computer::testing::MockPlatform;
use companion_models::ModelProvider;
use companion_platform::PlatformBackend;
use companion_protocol::EventEnvelope;
use companion_protocol::{
    now_unix_ms, ChatMessage, CompanionEvent, ConfirmationRequest, ExecutionProfile, MessageRole,
    ProviderConfig, ProviderKind, VoiceMode,
};
use companion_runtime::{
    ChatSendRequest, Companion, CompanionConfig, ExecutionSettingsPatch, OpenCodeConnectRequest,
    OpenCodePromptInput, SettingsPatch, VoiceTurnResult,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

#[derive(Clone)]
enum Script {
    Text(String),
    ToolCall { name: String, arguments: Value },
    Slow(Vec<(String, u64)>),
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
            let (tx, rx) =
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

    // Website aliases open a URL (never ShellExecute on a bare word like
    // "infojobs", which failed with Win32 error 2 in Live Mode).
    let mut rx = h.companion.events().subscribe();
    let started = h
        .companion
        .start_live(None, "metete en infojobs".into())
        .await
        .unwrap();
    assert!(started.direct);
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("task finished");
    assert!(h
        .platform
        .opened_apps()
        .iter()
        .any(|a| a == "path:https://www.infojobs.net/"));
    // Bare website follow-up ("LinkedIn.") opens the canonical URL directly.
    let mut rx = h.companion.events().subscribe();
    let started = h
        .companion
        .start_live(None, "LinkedIn.".into())
        .await
        .unwrap();
    assert!(started.direct);
    wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { .. })
    })
    .await
    .expect("task finished");
    assert!(h
        .platform
        .opened_apps()
        .iter()
        .any(|a| a == "path:https://www.linkedin.com/"));
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn live_planner_pauses_for_a_keyboard_answer_without_opening_a_capture() {
    let h = harness(vec![
        Script::ToolCall {
            name: "ask_user".into(),
            arguments: json!({ "question": "Which label should this task use?" }),
        },
        Script::ToolCall {
            name: "finish_task".into(),
            arguments: json!({ "summary": "The label was accepted.", "success": true }),
        },
    ])
    .await;
    let mut rx = h.companion.events().subscribe();
    let task = h
        .companion
        .start_live(
            None,
            "Ask me to choose a label before completing this task.".into(),
        )
        .await
        .unwrap();
    assert!(!task.direct);
    let shown = wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::AgentQuestion { active: true, .. })
    })
    .await
    .expect("planner displayed a question");
    let CompanionEvent::AgentQuestion { question_id, .. } = shown else {
        unreachable!()
    };
    assert_eq!(h.llm.request_count(), 1);
    assert!(h
        .companion
        .answer_live_question_for("older-question", "wrong label".into())
        .is_err());
    h.companion
        .answer_live_question_for(&question_id, "sample blue label".into())
        .unwrap();
    let finished = wait_for(&mut rx, 3_000, |ev| {
        assert!(!matches!(ev, CompanionEvent::Dictation { scope: Some(scope), .. } if scope == "question"));
        matches!(ev, CompanionEvent::TaskFinished { task_id, .. } if task_id == &task.task.id)
    })
    .await
    .expect("same task finished after the typed answer");
    assert!(matches!(
        finished,
        CompanionEvent::TaskFinished {
            state: companion_protocol::TaskState::Completed,
            ..
        }
    ));
    let requests = h.llm.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].to_string().contains("sample blue label"));
    assert!(!requests[1].to_string().contains("wrong label"));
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
    assert!(confirmation.consequences.to_lowercase().contains("unsaved"));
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
    let confirmation_id = match wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::ConfirmationRequested { .. })
    })
    .await
    .expect("confirmation")
    {
        CompanionEvent::ConfirmationRequested { request } => request.id,
        _ => unreachable!(),
    };
    let calls = h.llm.request_count();
    assert!(matches!(
        h.companion.process_voice_transcript("para").await.unwrap(),
        VoiceTurnResult::Emergency { .. }
    ));
    assert_eq!(h.llm.request_count(), calls, "stop must be handled locally");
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
        .respond_confirmation(&confirmation_id, true, Some("once"))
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
    wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::TaskFinished { task_id, .. } if task_id == &started.task.id)
    })
    .await
    .expect("the attempted post-stop task must terminate");
    assert!(
        h.platform.opened_apps().is_empty(),
        "emergency latch must block new actions"
    );
    h.companion.clear_emergency();
    assert!(!h.companion.emergency().is_triggered());
    assert!(h
        .companion
        .respond_confirmation(&confirmation_id, true, Some("once"))
        .await
        .is_err());
}

#[tokio::test]
async fn remote_provider_requires_explicit_authorization_and_offline_blocks_it() {
    // Mark the provider explicitly remote for policy checks, but use the
    // loopback fixture for transport. Never wait for external DNS or a proxy.
    let h = harness(vec![Script::Text("authorized".into())]).await;
    let remote = ProviderConfig {
        id: "remote".into(),
        kind: ProviderKind::OpenAiCompatible,
        name: "Remote".into(),
        base_url: Some(h.llm.base_url.clone()),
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

    assert_eq!(h.llm.request_count(), 0, "offline must not reach transport");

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

    assert_eq!(h.llm.request_count(), 0, "hybrid still requires consent");

    // Only explicit authorization allows this provider to receive the prompt.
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
    let outcome = wait_for(&mut rx, 5_000, |ev| {
        matches!(
            ev,
            CompanionEvent::MessageFailed { .. } | CompanionEvent::MessageCompleted { .. }
        )
    })
    .await
    .expect("outcome event");
    match outcome {
        CompanionEvent::MessageCompleted { content, .. } => assert_eq!(content, "authorized"),
        other => panic!("expected the authorized fixture response, got {other:?}"),
    }
    assert_eq!(h.llm.request_count(), 1);
}

#[tokio::test]
async fn settings_do_not_change_in_memory_if_validation_or_write_fails() {
    let h = harness(vec![]).await;
    let original = h.companion.config();
    let execution = ExecutionSettingsPatch {
        hotkey: Some("Ctrl+Shift+Space".into()),
        theme: Some("invalid-theme".into()),
        ..Default::default()
    };
    assert!(h
        .companion
        .update_settings(SettingsPatch {
            execution: Some(execution.clone()),
            voice: None,
        })
        .is_err());
    assert_eq!(h.companion.config().execution, original.execution);

    // Block writes by making this test's config file path a directory.
    let config_file = h.companion.config_path();
    std::fs::rename(config_file, config_file.with_extension("backup")).unwrap();
    std::fs::create_dir(config_file).unwrap();
    assert!(h
        .companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                theme: Some("dark".into()),
                ..execution
            }),
            voice: None,
        })
        .is_err());
    assert_eq!(h.companion.config().execution, original.execution);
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
    // Voice start without a configured ASR engine (and with Hex auto-detection
    // disabled, as in CI/headless runs) returns a clear error instead of crashing.
    std::env::set_var("OPENDIVE_DISABLE_HEX_AUTODETECT", "1");
    let err = h
        .companion
        .voice_start(VoiceMode::PushToTalk, None)
        .await
        .unwrap_err();
    std::env::remove_var("OPENDIVE_DISABLE_HEX_AUTODETECT");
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

// ---------------------------------------------------------------------------
// OpenCode V2 provider and Hex dictation (mock local services)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MockV2 {
    prompts: Arc<Mutex<Vec<Value>>>,
    creates: Arc<Mutex<Vec<Value>>>,
    deletes: Arc<AtomicUsize>,
    notify: Arc<tokio::sync::broadcast::Sender<()>>,
    reply: String,
}

impl MockV2 {
    async fn start() -> (Self, String) {
        Self::start_with("Hello").await
    }

    async fn start_with(reply: &str) -> (Self, String) {
        let (notify, _) = tokio::sync::broadcast::channel(16);
        let state = Self {
            prompts: Arc::new(Mutex::new(Vec::new())),
            creates: Arc::new(Mutex::new(Vec::new())),
            deletes: Arc::new(AtomicUsize::new(0)),
            notify: Arc::new(notify),
            reply: reply.to_string(),
        };
        let app = Router::new()
            .route("/api/info", get(mock_v2_info))
            .route("/api/model", get(mock_v2_models))
            .route("/api/session", post(mock_v2_create))
            .route(
                "/api/session/ses_mock",
                axum::routing::delete(mock_v2_delete),
            )
            .route("/api/session/ses_mock/prompt", post(mock_v2_prompt))
            .route("/api/event", get(mock_v2_events))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (state, format!("http://{addr}"))
    }
}

async fn mock_v2_info() -> Json<Value> {
    Json(json!({ "healthy": true, "version": "2.4.1-mock" }))
}

async fn mock_v2_models() -> Json<Value> {
    Json(json!({
        "models": [{
            "providerID": "opencode",
            "modelID": "mock-free",
            "name": "Mock Free",
            "variants": ["max"],
            "capabilities": { "tools": true },
            "limit": { "context": 8192 }
        }]
    }))
}

async fn mock_v2_create(State(st): State<MockV2>, Json(body): Json<Value>) -> Json<Value> {
    st.creates.lock().unwrap().push(body);
    Json(json!({ "id": "ses_mock" }))
}

async fn mock_v2_delete(State(st): State<MockV2>) -> Json<Value> {
    st.deletes.fetch_add(1, Ordering::SeqCst);
    Json(json!({}))
}

async fn mock_v2_prompt(State(st): State<MockV2>, Json(body): Json<Value>) -> Json<Value> {
    st.prompts.lock().unwrap().push(body);
    let _ = st.notify.send(());
    Json(json!({ "queued": true }))
}

async fn mock_v2_events(State(st): State<MockV2>) -> Response {
    let mut rx = st.notify.subscribe();
    let reply = st.reply.clone();
    let stream = futures_util::stream::once(async move {
        let _ = rx.recv().await;
        let events = [
            json!({"type": "session.text.delta", "data": {"sessionID": "ses_mock", "delta": reply}}),
            json!({"type": "session.execution.succeeded", "data": {"sessionID": "ses_mock"}}),
        ];
        let body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(body))
    });
    Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from_stream(stream))
        .unwrap()
}

#[tokio::test]
async fn opencode_provider_discovers_free_models_streams_chat_and_respects_offline() {
    let (v2, base_url) = MockV2::start().await;
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    companion
        .save_provider(ProviderConfig {
            id: "opencode".into(),
            kind: ProviderKind::OpenCode,
            name: "OpenCode mock".into(),
            base_url: Some(base_url.clone()),
            api_key_env: None,
            api_key: None,
            enabled: true,
            default_models: vec![],
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: Some(true),
        })
        .unwrap();
    let status = companion.test_provider("opencode").await.unwrap();
    assert_eq!(status.reachable, Some(true), "status: {status:?}");
    assert!(
        status.models_count >= 2,
        "base model + #max variant: {status:?}"
    );
    assert_eq!(status.base_url.as_deref(), Some(base_url.as_str()));

    let models = companion.list_models(true).await;
    let base = models
        .iter()
        .find(|m| m.reference.provider == "opencode" && m.reference.model == "mock-free")
        .expect("mock-free model should be discovered");
    assert_eq!(base.free, Some(true));
    assert!(
        !base.local,
        "cloud models fronted by the local OpenCode service must not be marked local"
    );
    assert!(
        base.capabilities.tool_calling,
        "OpenCode provider now bridges tools via JSON text"
    );
    assert!(models
        .iter()
        .any(|m| m.reference.provider == "opencode" && m.reference.model == "mock-free#max"));

    companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                profile: Some(ExecutionProfile::Free),
                default_model: Some(Some("opencode/mock-free".into())),
                ..Default::default()
            }),
            voice: None,
        })
        .unwrap();
    let mut rx = companion.events().subscribe();
    companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "Hi".into(),
            attachments: vec![],
            model: Some(companion_protocol::ModelRef::new("opencode", "mock-free")),
            ephemeral: true,
        })
        .await
        .unwrap();
    let completed = wait_for(&mut rx, 5_000, |ev| {
        matches!(ev, CompanionEvent::MessageCompleted { .. })
    })
    .await
    .expect("message completed");
    match completed {
        CompanionEvent::MessageCompleted { content, .. } => assert_eq!(content, "Hello"),
        other => panic!("unexpected event {other:?}"),
    }
    {
        let prompts = v2.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 1);
        let prompt_text = prompts[0]["text"].as_str().unwrap_or("");
        assert!(prompt_text.contains("User:\nHi"), "prompt: {prompt_text}");
        assert_eq!(prompts[0]["model"]["providerID"], "opencode");
        assert_eq!(prompts[0]["model"]["id"], "mock-free");
    }
    for _ in 0..30 {
        if v2.deletes.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let creates = v2.creates.lock().unwrap();
        assert_eq!(creates.len(), 1);
        assert_eq!(creates[0]["model"]["id"], "mock-free");
        assert_eq!(creates[0]["model"]["providerID"], "opencode");
        assert_eq!(creates[0]["permissions"][0]["action"], "*");
        assert_eq!(creates[0]["permissions"][0]["resource"], "*");
        assert_eq!(creates[0]["permissions"][0]["effect"], "deny");
    }
    assert!(
        v2.deletes.load(Ordering::SeqCst) >= 1,
        "the temporary OpenCode session must be deleted"
    );

    // Offline forbids remote inference even through the loopback OpenCode service.
    companion
        .update_settings(SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                profile: Some(ExecutionProfile::Offline),
                ..Default::default()
            }),
            voice: None,
        })
        .unwrap();
    let err = companion
        .send_chat(ChatSendRequest {
            session_id: None,
            content: "blocked".into(),
            attachments: vec![],
            model: Some(companion_protocol::ModelRef::new("opencode", "mock-free")),
            ephemeral: true,
        })
        .await
        .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("offline"),
        "error: {err}"
    );
    assert_eq!(
        v2.prompts.lock().unwrap().len(),
        1,
        "no prompt may reach OpenCode under the Offline profile"
    );
}

#[tokio::test]
async fn save_provider_preserves_inline_key_and_discovered_defaults() {
    let h = harness(vec![]).await;
    let mut first = mock_provider(&h.llm.base_url);
    first.api_key = Some("sk-secret-test".into());
    first.default_models = vec!["mock-local".into()];
    first.headers.insert("x-custom".into(), "1".into());
    let saved = h.companion.save_provider(first).unwrap();
    assert!(saved.has_api_key);
    assert_eq!(saved.default_models, vec!["mock-local".to_string()]);
    assert_eq!(saved.base_url.as_deref(), Some(h.llm.base_url.as_str()));

    // A later UI save with a blank key field and no default lists must not wipe them.
    let mut second = mock_provider(&h.llm.base_url);
    second.name = "Renamed".into();
    second.api_key = None;
    second.headers.clear();
    second.default_models.clear();
    let saved = h.companion.save_provider(second).unwrap();
    assert_eq!(saved.name, "Renamed");
    assert!(
        saved.has_api_key,
        "inline key must survive a partial UI save"
    );
    assert_eq!(saved.default_models, vec!["mock-local".to_string()]);
    let tested = h.companion.test_provider("mockllm").await.unwrap();
    assert_eq!(tested.reachable, Some(true));
}

async fn mock_hex_caps() -> Json<Value> {
    Json(json!({ "serviceCapture": true, "dictationPartials": true }))
}
#[derive(Clone, Default)]
struct MockCaptureTiming {
    starts: Arc<AtomicUsize>,
    finishes: Arc<AtomicUsize>,
    cancels: Arc<AtomicUsize>,
    hold_cancel: Arc<AtomicBool>,
    hold_finish: Arc<AtomicBool>,
    burst_partials: Arc<AtomicBool>,
    next_transcript: Arc<Mutex<Option<&'static str>>>,
    waiting: Arc<tokio::sync::Notify>,
    resume: Arc<tokio::sync::Notify>,
}

impl MockCaptureTiming {
    async fn pause_second_response(&self, counter: &AtomicUsize) {
        if counter.fetch_add(1, Ordering::SeqCst) == 1 {
            self.waiting.notify_one();
            self.resume.notified().await;
        }
    }

    async fn wait_until_pending(&self) {
        tokio::time::timeout(Duration::from_secs(3), self.waiting.notified())
            .await
            .expect("mock request reached the local service");
    }
}

async fn mock_hex_start(State(timing): State<MockCaptureTiming>) -> Json<Value> {
    timing.pause_second_response(&timing.starts).await;
    Json(json!({ "id": 7, "ownerToken": "owner-token" }))
}

async fn mock_hex_cancel(State(timing): State<MockCaptureTiming>) -> Json<Value> {
    timing.cancels.fetch_add(1, Ordering::SeqCst);
    if timing.hold_cancel.swap(false, Ordering::SeqCst) {
        timing.waiting.notify_one();
        timing.resume.notified().await;
    }
    Json(json!({}))
}
async fn mock_hex_partials(State(timing): State<MockCaptureTiming>) -> Response {
    let builder = Response::builder()
        .status(200)
        .header("content-type", "text/event-stream");
    if timing.burst_partials.load(Ordering::SeqCst) {
        let stream = futures_util::stream::unfold(0, |seq| async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let data = json!({ "stable": format!("sample {seq}"), "tentative": "" });
            Some((
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(format!(
                    "data: {data}\n\n"
                ))),
                seq + 1,
            ))
        });
        return builder.body(axum::body::Body::from_stream(stream)).unwrap();
    }
    let body = "data: {\"stable\":\"hola\",\"tentative\":\" mundo\"}\n\n".to_string();
    let stream = futures_util::stream::once(async move {
        Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(body))
    });
    builder.body(axum::body::Body::from_stream(stream)).unwrap()
}
async fn mock_hex_ok() -> Json<Value> {
    Json(json!({}))
}
async fn mock_hex_finish(State(timing): State<MockCaptureTiming>) -> Json<Value> {
    timing.pause_second_response(&timing.finishes).await;
    if timing.hold_finish.swap(false, Ordering::SeqCst) {
        timing.waiting.notify_one();
        timing.resume.notified().await;
    }
    let transcript = timing
        .next_transcript
        .lock()
        .unwrap()
        .take()
        .unwrap_or("hola mundo");
    Json(json!({ "transcript": transcript }))
}

#[tokio::test]
async fn hex_dictation_streams_partials_and_finishes_through_local_api() {
    let timing = MockCaptureTiming::default();
    let app = Router::new()
        .route("/capabilities", get(mock_hex_caps))
        .route("/dictations", post(mock_hex_start))
        .route("/dictations/7/partials", get(mock_hex_partials))
        .route("/dictations/7/heartbeat", post(mock_hex_ok))
        .route("/dictations/7/finish", post(mock_hex_finish))
        .route("/dictations/7/cancel", post(mock_hex_cancel))
        .with_state(timing.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let discovery_dir = tempfile::tempdir().unwrap();
    let discovery = discovery_dir.path().join("local-api.json");
    std::fs::write(
        &discovery,
        json!({ "port": addr.port(), "token": "hex-test-token" }).to_string(),
    )
    .unwrap();
    std::env::set_var("SEER_HEX", &discovery);

    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    let status = companion.hex_status().await;
    assert!(
        status.running && status.available && status.partials,
        "status: {status:?}"
    );

    let mut rx = companion.events().subscribe();
    companion.dictation_start().await.unwrap();
    let partial = wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::Dictation { active: true, partial, .. } if partial == "hola mundo")
    })
    .await
    .expect("partial dictation event");
    assert!(matches!(partial, CompanionEvent::Dictation { .. }));
    let transcript = companion.dictation_stop().await.unwrap();
    assert_eq!(transcript, "hola mundo");
    let final_ev = wait_for(&mut rx, 2_000, |ev| {
        matches!(ev, CompanionEvent::Dictation { active: false, final_text: Some(text), .. } if text == "hola mundo")
    })
    .await;
    assert!(final_ev.is_some(), "final dictation event expected");

    // Stop while the service is opening its second capture. The delayed
    // response must be discarded and the remote handle explicitly cancelled.
    let pending = companion.clone();
    let startup = tokio::spawn(async move { pending.dictation_start().await });
    timing.wait_until_pending().await;
    companion.dictation_cancel().await.unwrap();
    timing.resume.notify_one();
    assert!(startup.await.unwrap().is_err());
    assert_eq!(timing.cancels.load(Ordering::SeqCst), 1);

    // A final transcript arriving after an emergency cannot repopulate the
    // composer, even if the request was already inside the service.
    companion.dictation_start().await.unwrap();
    let pending = companion.clone();
    let finish = tokio::spawn(async move { pending.dictation_stop().await });
    timing.wait_until_pending().await;
    companion.emergency_stop();
    wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::EmergencyStop { active: true, .. })
    })
    .await
    .expect("emergency stopped dictation");
    timing.resume.notify_one();
    assert_eq!(finish.await.unwrap().unwrap(), "");
    assert_eq!(timing.cancels.load(Ordering::SeqCst), 2);
    assert!(companion.dictation_start().await.is_err());
    assert_eq!(timing.starts.load(Ordering::SeqCst), 3);
    while let Ok(event) = rx.try_recv() {
        assert!(!matches!(
            event.event,
            CompanionEvent::Dictation {
                final_text: Some(_),
                ..
            }
        ));
    }
    // A typed answer is an alternative to recording, not permission to
    // leave the microphone running after the question closes.
    companion.clear_emergency();
    let cancels_before_answer = timing.cancels.load(Ordering::SeqCst);
    let tasks = companion.clone();
    let mut question = tokio::spawn(async move {
        tasks
            .ask_user_voice(
                "Which color?".into(),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    });
    wait_for(&mut rx, 3_000, |ev| {
        matches!(ev, CompanionEvent::Dictation {
            scope: Some(scope), active: true, partial, ..
        } if scope == "question" && partial.is_empty())
    })
    .await
    .expect("question microphone started");
    timing.hold_cancel.store(true, Ordering::SeqCst);
    let typing = companion.clone();
    let typed = tokio::spawn(async move { typing.answer_live_question("blue".into()).await });
    timing.wait_until_pending().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut question)
            .await
            .is_err(),
        "answer reached the planner before Hex capture shutdown returned"
    );
    timing.resume.notify_one();
    typed.await.unwrap().unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(3), question)
        .await
        .expect("typed answer did not finish")
        .unwrap()
        .unwrap();
    assert_eq!(answer, "blue");
    assert_eq!(
        timing.cancels.load(Ordering::SeqCst),
        cancels_before_answer + 1,
        "release the question's capture before returning a typed answer"
    );

    // A user can still type while the slow speech-to-text finish request is
    // pending. The speech result must never replace that answer.
    timing.hold_finish.store(true, Ordering::SeqCst);
    let talk = companion.clone();
    let question = tokio::spawn(async move {
        talk.ask_user_voice(
            "Which color?".into(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
    });
    timing.wait_until_pending().await;
    companion
        .answer_live_question("green".into())
        .await
        .unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(2), question)
        .await
        .expect("typed answer did not preempt a held finish")
        .unwrap()
        .unwrap();
    assert_eq!(answer, "green");
    timing.resume.notify_one();
    assert_eq!(
        timing.cancels.load(Ordering::SeqCst),
        cancels_before_answer + 2
    );

    // Keep changing partials faster than the old polling sleep. The fixed
    // capture window must still close instead of waiting for quiet forever.
    timing.burst_partials.store(true, Ordering::SeqCst);
    let answer = tokio::time::timeout(
        Duration::from_secs(8),
        companion.ask_user_voice(
            "Which color?".into(),
            tokio_util::sync::CancellationToken::new(),
        ),
    )
    .await
    .expect("continuous partials starved the six-second capture deadline")
    .unwrap();
    assert_eq!(answer, "hola mundo");
    timing.burst_partials.store(false, Ordering::SeqCst);

    // The local emergency phrase is also reserved during a spoken question.
    // It must not be forwarded to the planner as an ordinary answer.
    *timing.next_transcript.lock().unwrap() = Some("para");
    let result = tokio::time::timeout(
        Duration::from_secs(4),
        companion.ask_user_voice(
            "Which color?".into(),
            tokio_util::sync::CancellationToken::new(),
        ),
    )
    .await
    .expect("spoken emergency did not finish the question");
    assert!(result.unwrap_err().to_string().contains("emergency stop"));
    assert!(companion.emergency().is_triggered());

    // A routine Live question does not grant microphone access. A keyboard
    // answer works without consulting Hex, and stale UI controls are refused.
    companion.clear_emergency();
    while rx.try_recv().is_ok() {}
    let starts_before = timing.starts.load(Ordering::SeqCst);
    let talk = companion.clone();
    let question = tokio::spawn(async move {
        talk.ask_user_question(
            "Choose a color.".into(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
    });
    let event = wait_for(&mut rx, 2_000, |ev| {
        matches!(ev, CompanionEvent::AgentQuestion { active: true, .. })
    })
    .await
    .expect("question should be displayed");
    let CompanionEvent::AgentQuestion { question_id, .. } = event else {
        unreachable!()
    };
    assert!(companion.start_question_microphone("outdated").is_err());
    assert!(companion
        .answer_live_question_for("outdated", "red".into())
        .is_err());
    assert_eq!(timing.starts.load(Ordering::SeqCst), starts_before);
    companion
        .answer_live_question_for(&question_id, "blue".into())
        .unwrap();
    assert_eq!(question.await.unwrap().unwrap(), "blue");
    assert_eq!(timing.starts.load(Ordering::SeqCst), starts_before);
    assert!(companion.start_question_microphone(&question_id).is_err());

    // One explicit microphone request is bound to the displayed ID and is
    // used once. OpenDive handles the normal one-window voice answer.
    let talk = companion.clone();
    let question = tokio::spawn(async move {
        talk.ask_user_question(
            "Choose a color.".into(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
    });
    let event = wait_for(&mut rx, 2_000, |ev| {
        matches!(ev, CompanionEvent::AgentQuestion { active: true, .. })
    })
    .await
    .expect("question should be displayed");
    let CompanionEvent::AgentQuestion { question_id, .. } = event else {
        unreachable!()
    };
    assert_eq!(timing.starts.load(Ordering::SeqCst), starts_before);
    companion.start_question_microphone(&question_id).unwrap();
    assert!(companion.start_question_microphone(&question_id).is_err());
    let answer = tokio::time::timeout(Duration::from_secs(4), question)
        .await
        .expect("voice answer did not finish")
        .unwrap()
        .unwrap();
    assert_eq!(answer, "hola mundo");
    assert_eq!(timing.starts.load(Ordering::SeqCst), starts_before + 1);
    std::env::remove_var("SEER_HEX");
}

#[tokio::test]
async fn opencode_provider_bridges_tool_calls_from_text_protocol() {
    let (v2, base_url) = MockV2::start_with(
        "\u{0060}\u{0060}\u{0060}json\n{\"tool\":\"ask_user\",\"arguments\":{\"question\":\"¿Cuál?\"}}\n\u{0060}\u{0060}\u{0060}",
    )
    .await;
    let provider = companion_opencode::OpenCodeProvider::new(
        "opencode",
        companion_opencode::OpenCodeClient::new(base_url),
        true,
    );
    let request = companion_models::ChatRequest {
        model: "mock-free".into(),
        turns: vec![
            companion_models::ChatTurn::System {
                content: "You are a planner.".into(),
            },
            companion_models::ChatTurn::User {
                content: "Elige carpeta".into(),
                images: vec![],
            },
        ],
        tools: vec![companion_models::ToolSpec::new(
            "ask_user",
            "Ask a short question",
            json!({"type": "object", "properties": {"question": {"type": "string"}}, "required": ["question"]}),
        )],
        temperature: None,
        max_tokens: None,
        stream: true,
    };
    let mut stream = provider
        .chat_stream(request, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    let mut text = String::new();
    let mut calls = Vec::new();
    let mut saw_done = false;
    while let Some(item) = stream.next().await {
        match item.unwrap() {
            companion_models::StreamEvent::TextDelta(delta) => text.push_str(&delta),
            companion_models::StreamEvent::ToolCallComplete(call) => calls.push(call),
            companion_models::StreamEvent::Done { .. } => {
                saw_done = true;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_done);
    assert!(
        text.trim().is_empty(),
        "raw tool JSON must not leak as chat text: {text}"
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "ask_user");
    assert_eq!(calls[0].arguments["question"], "¿Cuál?");
    let prompts = v2.prompts.lock().unwrap().clone();
    let prompt_text = prompts[0]["text"].as_str().unwrap_or("");
    assert!(
        prompt_text.contains("TOOL CALL PROTOCOL"),
        "prompt: {prompt_text}"
    );
    assert!(prompt_text.contains("- ask_user: Ask a short question"));
    {
        let creates = v2.creates.lock().unwrap();
        assert_eq!(creates[0]["permissions"][0]["effect"], "deny");
        assert_eq!(creates[0]["model"]["id"], "mock-free");
    }
}

// ---------------------------------------------------------------------------
// OpenCode Code Mode bridge (runtime <-> mock OpenCode V2 server)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MockCodeV2 {
    prompts: Arc<Mutex<Vec<Value>>>,
    session_models: Arc<Mutex<Vec<Value>>>,
    session_agents: Arc<Mutex<Vec<Value>>>,
    interrupts: Arc<AtomicUsize>,
    auth_headers: Arc<Mutex<Vec<String>>>,
    notify: Arc<tokio::sync::broadcast::Sender<()>>,
}

impl MockCodeV2 {
    async fn start() -> (Self, String) {
        let (notify, _) = tokio::sync::broadcast::channel(8);
        let state = Self {
            prompts: Arc::new(Mutex::new(Vec::new())),
            session_models: Arc::new(Mutex::new(Vec::new())),
            session_agents: Arc::new(Mutex::new(Vec::new())),
            interrupts: Arc::new(AtomicUsize::new(0)),
            auth_headers: Arc::new(Mutex::new(Vec::new())),
            notify: Arc::new(notify),
        };
        let app = Router::new()
            .route("/api/info", get(mock_code_info))
            .route(
                "/api/session",
                get(mock_code_sessions).post(mock_code_create),
            )
            .route("/api/session/ses_code/message", get(mock_code_messages))
            .route("/api/session/ses_code/prompt", post(mock_code_prompt))
            .route("/api/session/ses_code/interrupt", post(mock_code_interrupt))
            .route("/api/session/ses_code/model", post(mock_code_session_model))
            .route("/api/session/ses_code/agent", post(mock_code_session_agent))
            .route("/api/agent", get(mock_code_agents))
            .route("/api/model", get(mock_code_models))
            .route("/api/provider", get(mock_code_providers))
            .route("/api/event", get(mock_code_events))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (state, format!("http://{addr}"))
    }
}

async fn mock_code_info(State(st): State<MockCodeV2>, headers: HeaderMap) -> Json<Value> {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        st.auth_headers.lock().unwrap().push(auth.to_string());
    }
    Json(json!({ "healthy": true, "version": "2.4.1-mock" }))
}

async fn mock_code_sessions(
    uri: axum::http::Uri,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let order_ok = uri
        .query()
        .map(|q| q.split('&').any(|p| p == "order=desc" || p == "order=asc"))
        .unwrap_or(false);
    if !order_ok {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({ "message": "Expected \"asc\" | \"desc\"" })),
        ));
    }
    Ok(Json(json!([{
        "id": "ses_code",
        "title": "Code Mode Test",
        "time": { "updated": 123 }
    }])))
}

async fn mock_code_create(Json(body): Json<Value>) -> Json<Value> {
    let title = body
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("New session");
    Json(json!({ "data": { "id": "ses_code", "title": title } }))
}

async fn mock_code_messages() -> Json<Value> {
    Json(json!([
        { "type": "user", "id": "msg_1", "text": "Hola OpenCode" },
        { "type": "assistant", "id": "msg_2", "content": [{ "type": "text", "text": "Hola desde el mock" }] }
    ]))
}

async fn mock_code_prompt(State(st): State<MockCodeV2>, Json(body): Json<Value>) -> Json<Value> {
    st.prompts.lock().unwrap().push(body);
    let _ = st.notify.send(());
    Json(json!({ "data": { "id": "msg_prompt", "sessionID": "ses_code", "type": "user" } }))
}

async fn mock_code_session_model(
    State(st): State<MockCodeV2>,
    Json(body): Json<Value>,
) -> axum::http::StatusCode {
    st.session_models.lock().unwrap().push(body);
    axum::http::StatusCode::NO_CONTENT
}

async fn mock_code_session_agent(
    State(st): State<MockCodeV2>,
    Json(body): Json<Value>,
) -> axum::http::StatusCode {
    st.session_agents.lock().unwrap().push(body);
    axum::http::StatusCode::NO_CONTENT
}

async fn mock_code_interrupt(State(st): State<MockCodeV2>) -> Json<Value> {
    st.interrupts.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "interrupted": true }))
}

async fn mock_code_agents() -> Json<Value> {
    Json(json!({ "data": [
        { "id": "build", "name": "Build", "description": "Default agent", "mode": "primary" },
        { "id": "plan", "name": "Plan", "description": "Read-only planner", "mode": "primary" }
    ] }))
}

async fn mock_code_models() -> Json<Value> {
    Json(json!({ "models": [
        { "providerID": "opencode", "modelID": "mock-free", "name": "Mock Free", "variants": ["max"] }
    ] }))
}

async fn mock_code_providers() -> Json<Value> {
    Json(json!({ "data": { "providers": [
        { "id": "opencode", "name": "OpenCode", "models": {} }
    ] } }))
}

async fn mock_code_events(State(st): State<MockCodeV2>) -> Response {
    let mut rx = st.notify.subscribe();
    let stream = futures_util::stream::once(async move {
        let _ = rx.recv().await;
        let chunk = "data: {\"type\":\"session.text.delta\",\"data\":{\"sessionID\":\"ses_code\",\"delta\":\"Hola\"}}\n\n";
        Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(chunk))
    });
    Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from_stream(stream))
        .unwrap()
}

#[tokio::test]
async fn opencode_code_mode_bridge_connects_lists_sessions_prompts_and_streams_events() {
    use base64::Engine as _;

    let (server, base_url) = MockCodeV2::start().await;
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();

    let status = companion
        .opencode_connect(OpenCodeConnectRequest {
            base_url: Some(base_url.clone()),
            password: Some("secret".into()),
            directory: None,
        })
        .await
        .unwrap();
    assert!(status.available, "status: {status:?}");
    assert_eq!(status.base_url.as_deref(), Some(base_url.as_str()));
    assert!(
        status.detail.contains("2.4.1-mock"),
        "detail: {}",
        status.detail
    );

    // Password is sent as Basic auth (username opencode).
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("opencode:secret")
    );
    let auth = server.auth_headers.lock().unwrap().clone();
    assert!(
        auth.iter().any(|h| h == &expected),
        "expected Basic auth header, got {auth:?}"
    );

    let agents = companion.opencode_agents().await.unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].name, "Build");
    assert_eq!(agents[1].name, "Plan");

    let models = companion.opencode_models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model_id, "mock-free");
    assert_eq!(models[0].variants, vec!["max".to_string()]);

    let providers = companion.opencode_providers().await.unwrap();
    assert_eq!(providers.providers.len(), 1);
    assert_eq!(providers.providers[0].id, "opencode");

    let created = companion
        .opencode_create_session(Some("Code Mode Test".into()))
        .await
        .unwrap();
    assert_eq!(created.id, "ses_code");
    assert_eq!(created.title, "Code Mode Test");

    let sessions = companion.opencode_sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_code");

    let messages = companion.opencode_messages("ses_code").await.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].text, "Hola OpenCode");
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].text, "Hola desde el mock");

    let mut rx = companion.events().subscribe();
    companion
        .opencode_prompt(OpenCodePromptInput {
            session_id: "ses_code".into(),
            text: "Explica este repositorio".into(),
            provider_id: Some("opencode".into()),
            model_id: Some("mock-free".into()),
            variant: Some("max".into()),
            agent: Some("build".into()),
        })
        .await
        .unwrap();

    let streamed = wait_for(&mut rx, 3_000, |ev| {
        matches!(
            ev,
            CompanionEvent::OpenCodeEvent { payload }
                if payload.get("type").and_then(|v| v.as_str()) == Some("session.text.delta")
        )
    })
    .await
    .expect("OpenCode SSE event should be forwarded to the UI bus");
    match streamed {
        CompanionEvent::OpenCodeEvent { payload } => {
            assert_eq!(payload["data"]["sessionID"], "ses_code");
            assert_eq!(payload["data"]["delta"], "Hola");
        }
        other => panic!("unexpected event {other:?}"),
    }

    // V2 binds model/agent to the session before prompting.
    let models = server.session_models.lock().unwrap().clone();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["model"]["id"], "mock-free");
    assert_eq!(models[0]["model"]["providerID"], "opencode");
    assert_eq!(models[0]["model"]["variant"], "max");
    let agents = server.session_agents.lock().unwrap().clone();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["agent"], "build");

    let prompts = server.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["text"], "Explica este repositorio");
    assert_eq!(prompts[0]["model"]["id"], "mock-free");
    assert_eq!(prompts[0]["model"]["providerID"], "opencode");
    assert_eq!(prompts[0]["model"]["variant"], "max");
    assert_eq!(prompts[0]["agent"], "build");

    companion.opencode_interrupt("ses_code").await.unwrap();
    assert_eq!(server.interrupts.load(Ordering::SeqCst), 1);

    let status_again = companion.opencode_status().await;
    assert!(status_again.available);
    assert_eq!(status_again.base_url.as_deref(), Some(base_url.as_str()));
}

#[derive(Clone)]
struct AccountsState {
    credentials: Arc<Mutex<Vec<Value>>>,
    connect_bodies: Arc<Mutex<Vec<Value>>>,
    activated: Arc<Mutex<Vec<String>>>,
    deleted: Arc<Mutex<Vec<String>>>,
    oauth_status: Arc<Mutex<String>>,
    oauth_cancelled: Arc<AtomicUsize>,
    model_requests: Arc<AtomicUsize>,
}

impl AccountsState {
    fn new() -> Self {
        Self {
            credentials: Arc::new(Mutex::new(vec![
                json!({
                    "id": "cred_personal",
                    "integrationID": "opencode-go",
                    "label": "Personal Go",
                    "active": true,
                    "value": { "type": "key", "key": "sk-personal-secret" }
                }),
                json!({
                    "id": "cred_work",
                    "integrationID": "opencode-go",
                    "label": "Work Go",
                    "active": false,
                    "value": { "type": "key", "key": "sk-work-secret" }
                }),
                json!({
                    "id": "cred_minimax",
                    "integrationID": "minimax",
                    "label": "MiniMax",
                    "active": true,
                    "value": { "type": "key", "key": "sk-other-secret" }
                }),
            ])),
            connect_bodies: Arc::new(Mutex::new(Vec::new())),
            activated: Arc::new(Mutex::new(Vec::new())),
            deleted: Arc::new(Mutex::new(Vec::new())),
            oauth_status: Arc::new(Mutex::new("pending".into())),
            oauth_cancelled: Arc::new(AtomicUsize::new(0)),
            model_requests: Arc::new(AtomicUsize::new(0)),
        }
    }

    async fn start() -> (Self, String) {
        let state = Self::new();
        let app = Router::new()
            .route("/api/info", get(mock_accounts_info))
            .route("/api/model", get(mock_accounts_models))
            .route("/api/integration/opencode", get(mock_integration_opencode))
            .route("/api/integration/opencode-go", get(mock_integration_go))
            .route("/api/integration/{id}/connect/key", post(mock_connect_key))
            .route("/api/credential", get(mock_list_credentials))
            .route(
                "/api/credential/{id}/activate",
                post(mock_activate_credential),
            )
            .route("/api/credential/{id}", delete(mock_delete_credential))
            .route(
                "/api/integration/opencode/connect/oauth",
                post(mock_start_oauth),
            )
            .route(
                "/api/integration/opencode/connect/oauth/{attempt}",
                get(mock_oauth_status).delete(mock_cancel_oauth),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (state, format!("http://{addr}"))
    }
}

async fn mock_accounts_info() -> Json<Value> {
    Json(json!({ "healthy": true, "version": "2.4.1-mock" }))
}

async fn mock_accounts_models(State(st): State<AccountsState>) -> Json<Value> {
    st.model_requests.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "data": [
        { "providerID": "opencode-go", "modelID": "muse-ember-1.1-free", "name": "Muse Ember 1.1 Free", "cost": [{ "input": 0, "output": 0 }], "variants": ["low", "max"] },
        { "providerID": "opencode", "modelID": "mock-free", "name": "Mock Free", "cost": [{ "input": 0, "output": 0 }] }
    ] }))
}

async fn mock_integration_opencode() -> Json<Value> {
    Json(json!({
        "location": { "directory": "mock" },
        "data": {
            "id": "opencode",
            "name": "OpenCode",
            "methods": [
                { "type": "key", "label": "API key (service account)" },
                { "id": "device", "type": "oauth", "label": "OpenCode account" }
            ],
            "connections": []
        }
    }))
}

async fn mock_integration_go(State(st): State<AccountsState>) -> Json<Value> {
    let creds = st.credentials.lock().unwrap().clone();
    let connections: Vec<Value> = creds
        .iter()
        .filter(|c| c["integrationID"] == "opencode-go")
        .map(|c| {
            json!({
                "type": "credential",
                "id": c["id"],
                "label": c["label"],
                "method": "key"
            })
        })
        .collect();
    Json(json!({
        "location": { "directory": "mock" },
        "data": {
            "id": "opencode-go",
            "name": "OpenCode Go",
            "methods": [{ "type": "key" }],
            "connections": connections
        }
    }))
}

async fn mock_connect_key(
    State(st): State<AccountsState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<Value>,
) -> axum::http::StatusCode {
    use axum::http::StatusCode;
    if id != "opencode-go" && id != "opencode" {
        return StatusCode::NOT_FOUND;
    }
    st.connect_bodies
        .lock()
        .unwrap()
        .push(json!({ "integration": id, "body": body.clone() }));
    let key = body
        .get("key")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let label = body
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or("Linked account")
        .to_string();
    let mut creds = st.credentials.lock().unwrap();
    for cred in creds.iter_mut() {
        if cred["integrationID"] == id {
            cred["active"] = json!(false);
        }
    }
    creds.push(json!({
        "id": "cred_linked",
        "integrationID": id,
        "label": label,
        "active": true,
        "value": {
            "type": "key",
            "key": key,
            "metadata": { "secret": "must-not-leak" }
        }
    }));
    StatusCode::NO_CONTENT
}

async fn mock_list_credentials(State(st): State<AccountsState>) -> Json<Value> {
    Json(json!({ "data": st.credentials.lock().unwrap().clone() }))
}

async fn mock_activate_credential(
    State(st): State<AccountsState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::http::StatusCode {
    use axum::http::StatusCode;
    let mut creds = st.credentials.lock().unwrap();
    let Some(target) = creds.iter().find(|c| c["id"] == id).cloned() else {
        return StatusCode::NOT_FOUND;
    };
    let integration = target["integrationID"].clone();
    for cred in creds.iter_mut() {
        if cred["integrationID"] == integration {
            cred["active"] = json!(cred["id"] == id);
        }
    }
    st.activated.lock().unwrap().push(id);
    StatusCode::NO_CONTENT
}

async fn mock_delete_credential(
    State(st): State<AccountsState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::http::StatusCode {
    use axum::http::StatusCode;
    let mut creds = st.credentials.lock().unwrap();
    let before = creds.len();
    creds.retain(|c| c["id"] != id);
    if creds.len() == before {
        return StatusCode::NOT_FOUND;
    }
    st.deleted.lock().unwrap().push(id);
    StatusCode::NO_CONTENT
}

async fn mock_start_oauth(State(st): State<AccountsState>, Json(body): Json<Value>) -> Json<Value> {
    *st.oauth_status.lock().unwrap() = "pending".into();
    Json(json!({
        "location": { "directory": "mock" },
        "data": {
            "attemptID": "con_mock",
            "url": "https://opencode.ai/console/device?user_code=TEST-CODE",
            "instructions": "Enter code: TEST-CODE",
            "mode": "auto",
            "time": { "created": 1, "expires": 2 },
            "echoLabel": body.get("label").cloned().unwrap_or(Value::Null)
        }
    }))
}

async fn mock_oauth_status(State(st): State<AccountsState>) -> Json<Value> {
    let status = st.oauth_status.lock().unwrap().clone();
    let mut data = json!({
        "status": status,
        "time": { "created": 1, "expires": 2 }
    });
    if status == "failed" {
        data["message"] = json!("device code rejected");
    }
    Json(json!({ "location": { "directory": "mock" }, "data": data }))
}

async fn mock_cancel_oauth(State(st): State<AccountsState>) -> axum::http::StatusCode {
    st.oauth_cancelled.fetch_add(1, Ordering::SeqCst);
    axum::http::StatusCode::NO_CONTENT
}

#[tokio::test]
async fn opencode_account_linking_key_activation_removal_and_oauth() {
    let (state, base_url) = AccountsState::start().await;
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    companion
        .opencode_connect(OpenCodeConnectRequest {
            base_url: Some(base_url),
            password: Some("secret".into()),
            directory: None,
        })
        .await
        .unwrap();

    // Initial account list: only OpenCode/OpenCode Go integrations and credential
    // metadata (no MiniMax credential, no secret values).
    let accounts = companion.opencode_accounts().await.unwrap();
    assert_eq!(accounts.integrations.len(), 2);
    assert_eq!(accounts.credentials.len(), 2);
    let serialized = serde_json::to_string(&accounts).unwrap();
    assert!(!serialized.contains("sk-personal-secret"));
    assert!(!serialized.contains("sk-work-secret"));
    assert!(!serialized.contains("sk-other-secret"));
    assert!(!serialized.contains("cred_minimax"));
    let opencode = accounts
        .integrations
        .iter()
        .find(|i| i.id == "opencode")
        .unwrap();
    assert!(opencode
        .methods
        .iter()
        .any(|m| m.id.as_deref() == Some("device") && m.method_type == "oauth"));

    // Linking the key stores it in OpenCode (mock) and refreshes the model
    // catalog from the connected service, exposing OpenCode Go free models.
    let linked = companion
        .opencode_connect_key("opencode-go", "  sk-new-secret  ", Some("  My Go  ".into()))
        .await
        .unwrap();
    let bodies = state.connect_bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["integration"], "opencode-go");
    assert_eq!(bodies[0]["body"]["key"], "sk-new-secret");
    assert_eq!(bodies[0]["body"]["label"], "My Go");
    let cred = linked
        .credentials
        .iter()
        .find(|c| c.id == "cred_linked")
        .expect("new credential listed");
    assert_eq!(cred.label, "My Go");
    assert!(cred.active);
    assert_eq!(cred.kind.as_deref(), Some("key"));
    let serialized = serde_json::to_string(&linked).unwrap();
    assert!(!serialized.contains("sk-new-secret"));
    assert!(!serialized.contains("must-not-leak"));

    let models = companion.list_models(false).await;
    let muse = models
        .iter()
        .find(|m| {
            m.reference.provider == "opencode"
                && m.reference.model == "opencode-go/muse-ember-1.1-free"
        })
        .expect("OpenCode Go Muse model discovered after linking");
    assert_eq!(muse.free, Some(true));

    // Validation and ownership limits.
    assert!(companion
        .opencode_connect_key("minimax", "sk-x", None)
        .await
        .is_err());
    assert!(companion
        .opencode_connect_key("opencode-go", "   ", None)
        .await
        .is_err());
    assert!(companion
        .opencode_activate_credential("cred_minimax")
        .await
        .is_err());
    assert!(companion
        .opencode_remove_credential("cred_minimax")
        .await
        .is_err());
    assert!(state.activated.lock().unwrap().is_empty());
    assert!(state.deleted.lock().unwrap().is_empty());

    // Switch active credential.
    let switched = companion
        .opencode_activate_credential("cred_work")
        .await
        .unwrap();
    assert_eq!(
        state.activated.lock().unwrap().as_slice(),
        &["cred_work".to_string()]
    );
    assert!(
        switched
            .credentials
            .iter()
            .find(|c| c.id == "cred_work")
            .unwrap()
            .active
    );
    assert!(
        !switched
            .credentials
            .iter()
            .find(|c| c.id == "cred_linked")
            .unwrap()
            .active
    );

    // Remove the linked credential.
    let removed = companion
        .opencode_remove_credential("cred_linked")
        .await
        .unwrap();
    assert!(!removed.credentials.iter().any(|c| c.id == "cred_linked"));
    assert_eq!(
        state.deleted.lock().unwrap().as_slice(),
        &["cred_linked".to_string()]
    );

    // OAuth device flow for the OpenCode account.
    assert!(companion
        .opencode_start_oauth("opencode-go", "device", None)
        .await
        .is_err());
    assert!(companion
        .opencode_start_oauth("opencode", "key", None)
        .await
        .is_err());
    let attempt = companion
        .opencode_start_oauth("opencode", "device", Some("Me".into()))
        .await
        .unwrap();
    assert_eq!(attempt.attempt_id, "con_mock");
    assert!(attempt.url.starts_with("https://"));
    assert_eq!(
        attempt.instructions.as_deref(),
        Some("Enter code: TEST-CODE")
    );
    assert_eq!(
        companion
            .opencode_oauth_status("opencode", "con_mock")
            .await
            .unwrap()
            .status,
        "pending"
    );
    *state.oauth_status.lock().unwrap() = "complete".into();
    let before = state.model_requests.load(Ordering::SeqCst);
    let complete = companion
        .opencode_oauth_status("opencode", "con_mock")
        .await
        .unwrap();
    assert_eq!(complete.status, "complete");
    assert!(
        state.model_requests.load(Ordering::SeqCst) > before,
        "completed OAuth attempt refreshes the model catalog"
    );
    companion
        .opencode_cancel_oauth("opencode", "con_mock")
        .await
        .unwrap();
    assert_eq!(state.oauth_cancelled.load(Ordering::SeqCst), 1);
    assert!(companion
        .opencode_cancel_oauth("opencode-go", "con_mock")
        .await
        .is_err());
}
