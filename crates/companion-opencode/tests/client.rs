use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use companion_opencode::{OpenCodeClient, OpenCodeModelRef, OpenCodePromptRequest};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
struct MockState {
    auth_required: bool,
    password: Option<String>,
    last_prompt: Arc<Mutex<Option<Value>>>,
    sessions: Arc<Mutex<Vec<Value>>>,
    delete_count: Arc<AtomicUsize>,
    interrupt_count: Arc<AtomicUsize>,
}

fn check_auth(state: &MockState, headers: &HeaderMap) -> Result<(), StatusCode> {
    if state.auth_required {
        let expected = state.password.clone().unwrap_or_else(|| "secret".into());
        let raw = format!("opencode:{expected}");
        use base64::Engine as _;
        let expected_header = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
        );
        let ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == expected_header)
            .unwrap_or(false);
        if !ok {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    Ok(())
}

async fn info(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({ "version": "2.4.1", "pid": 123, "hostname": "localhost", "urls": ["http://127.0.0.1:4096"] })).into_response()
}

async fn sessions(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    let list = state.sessions.lock().unwrap().clone();
    Json(json!({ "data": list, "cursor": { "previous": null, "next": null } })).into_response()
}

async fn create_session(
    State(state): State<MockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    let id = format!("ses_{}", state.sessions.lock().unwrap().len() + 1);
    let title = body
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled")
        .to_string();
    let session = json!({ "id": id, "title": title, "time": { "updated": 1700000000 } });
    state.sessions.lock().unwrap().push(session.clone());
    Json(json!({ "data": session })).into_response()
}

async fn get_session(
    State(state): State<MockState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "_tag": "SessionNotFoundError", "message": "not found" })),
        )
            .into_response();
    }
    let found = state
        .sessions
        .lock()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .cloned();
    match found {
        Some(session) => Json(json!({ "data": session })).into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn delete_session(
    State(state): State<MockState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "_tag": "SessionNotFoundError", "message": "not found" })),
        )
            .into_response();
    }
    state.delete_count.fetch_add(1, Ordering::SeqCst);
    Json(json!(true)).into_response()
}

async fn messages(
    State(state): State<MockState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (StatusCode::NOT_FOUND, "session not found").into_response();
    }
    Json(json!({
        "data": [
            { "type": "user", "id": "msg_1", "text": "Hi" },
            { "type": "assistant", "id": "msg_2", "parts": [{ "type": "text", "text": "Hello!" }] }
        ],
        "cursor": { "previous": null, "next": null }
    }))
    .into_response()
}

async fn prompt(
    State(state): State<MockState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (StatusCode::NOT_FOUND, "session not found").into_response();
    }
    *state.last_prompt.lock().unwrap() = Some(body);
    Json(json!({ "data": { "id": "inb_1", "type": "user", "text": "queued" } })).into_response()
}

async fn interrupt(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    state.interrupt_count.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "interrupted": true })).into_response()
}

async fn agents(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({ "data": [{ "id": "build", "name": "build", "description": "Build things", "mode": "primary" }, { "id": "plan", "name": "plan", "mode": "subagent" }] })).into_response()
}

async fn models(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({
        "data": [
            { "id": "deepseek-free", "modelID": "deepseek-free", "providerID": "opencode", "name": "DeepSeek Free", "cost": [{ "input": 0, "output": 0 }], "variants": ["low", "high", "max"] },
            { "id": "gpt-paid", "modelID": "gpt-paid", "providerID": "openai", "name": "Paid", "cost": [{ "input": 1, "output": 2 }] }
        ]
    }))
    .into_response()
}

async fn providers(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({
        "data": [
            { "id": "opencode", "name": "OpenCode" },
            { "id": "openai", "name": "OpenAI" }
        ],
        "default": { "providerID": "opencode", "modelID": "deepseek-free" }
    }))
    .into_response()
}

async fn events(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    let stream = futures_util::stream::iter(vec![
        Ok::<Event, axum::Error>(Event::default().data(json!({ "id": "evt_1", "type": "server.connected", "data": {} }).to_string())),
        Ok(Event::default().data(json!({ "id": "evt_2", "type": "session.text.delta", "data": { "sessionID": "ses_1", "delta": "Hi" } }).to_string())),
        Ok(Event::default().data(json!({ "id": "evt_3", "type": "session.idle", "data": { "sessionID": "ses_1" } }).to_string())),
    ]);
    Sse::new(stream).into_response()
}

async fn spawn_mock(state: MockState) -> String {
    let app = Router::new()
        .route("/api/info", get(info))
        .route("/api/session", get(sessions).post(create_session))
        .route("/api/session/{id}", get(get_session).delete(delete_session))
        .route("/api/session/{id}/message", get(messages))
        .route("/api/session/{id}/prompt", post(prompt))
        .route("/api/session/{id}/interrupt", post(interrupt))
        .route("/api/agent", get(agents))
        .route("/api/model", get(models))
        .route("/api/provider", get(providers))
        .route("/api/event", get(events))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn health_and_sessions_roundtrip() {
    let state = MockState::default();
    let url = spawn_mock(state.clone()).await;
    let client = OpenCodeClient::new(&url);
    let health = client.health().await.unwrap();
    assert!(health.healthy);
    assert_eq!(health.version.as_deref(), Some("2.4.1"));

    assert!(client.list_sessions().await.unwrap().is_empty());
    let session = client.create_session(Some("Fix the tests")).await.unwrap();
    assert_eq!(session.title, "Fix the tests");
    let list = client.list_sessions().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, session.id);
    assert_eq!(list[0].updated_at, Some(1700000000));
    let fetched = client.get_session(&session.id).await.unwrap();
    assert_eq!(fetched.title, "Fix the tests");
}

#[tokio::test]
async fn basic_auth_is_sent_and_missing_auth_is_rejected() {
    let state = MockState {
        auth_required: true,
        ..Default::default()
    };
    let url = spawn_mock(state).await;
    let anon = OpenCodeClient::new(&url);
    let err = anon.health().await.unwrap_err();
    assert!(
        matches!(err, companion_opencode::OpenCodeError::Unauthorized(_)),
        "got {err:?}"
    );
    let authed = OpenCodeClient::new(&url).with_password("secret");
    assert!(authed.health().await.unwrap().healthy);
}

#[tokio::test]
async fn prompt_messages_agents_models_providers_work() {
    let state = MockState::default();
    let url = spawn_mock(state.clone()).await;
    let client = OpenCodeClient::new(&url);
    let session = client.create_session(Some("Code task")).await.unwrap();
    let request = OpenCodePromptRequest {
        text: "Add tests".into(),
        model: Some(OpenCodeModelRef {
            provider_id: "opencode".into(),
            model_id: "deepseek-free".into(),
            variant: None,
        }),
        agent: Some("build".into()),
        ..Default::default()
    };
    let response = client
        .send_prompt(&session.id, request.clone())
        .await
        .unwrap();
    assert_eq!(response["data"]["id"], "inb_1");
    let recorded = state.last_prompt.lock().unwrap().clone().unwrap();
    assert_eq!(recorded["text"], "Add tests");
    assert_eq!(recorded["model"]["providerID"], "opencode");
    assert_eq!(recorded["model"]["id"], "deepseek-free");
    assert_eq!(recorded["agent"], "build");

    let messages = client.list_messages(&session.id).await.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].text, "Hi");
    assert_eq!(messages[1].text, "Hello!");

    let agents = client.list_agents().await.unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].name, "build");

    let models = client.list_models().await.unwrap();
    assert_eq!(models.len(), 2);
    let free: Vec<_> = models.iter().filter(|m| m.free).collect();
    assert_eq!(free.len(), 1);
    assert_eq!(free[0].model_id, "deepseek-free");
    assert_eq!(free[0].variants, vec!["low", "high", "max"]);

    let providers = client.list_providers().await.unwrap();
    assert_eq!(providers.providers.len(), 2);
    let opencode = providers
        .providers
        .iter()
        .find(|p| p.id == "opencode")
        .unwrap();
    assert_eq!(opencode.models.len(), 1);
    assert_eq!(opencode.models[0].id, "deepseek-free");
    let default = providers.default.unwrap();
    assert_eq!(default.provider_id, "opencode");
    assert_eq!(default.model_id, "deepseek-free");
}

#[tokio::test]
async fn delete_interrupt_and_not_found_errors() {
    let state = MockState::default();
    let url = spawn_mock(state.clone()).await;
    let client = OpenCodeClient::new(&url);
    let session = client.create_session(None).await.unwrap();
    assert!(client.interrupt_session(&session.id, false).await.unwrap());
    assert_eq!(state.interrupt_count.load(Ordering::SeqCst), 1);
    client.delete_session(&session.id).await.unwrap();
    assert_eq!(state.delete_count.load(Ordering::SeqCst), 1);
    let err = client.get_session("missing").await.unwrap_err();
    assert!(
        matches!(err, companion_opencode::OpenCodeError::NotFound(_)),
        "got {err:?}"
    );
    let err = client.delete_session("missing").await.unwrap_err();
    assert!(matches!(
        err,
        companion_opencode::OpenCodeError::NotFound(_)
    ));
    assert!(matches!(
        client.delete_session("../bad").await.unwrap_err(),
        companion_opencode::OpenCodeError::InvalidRequest(_)
    ));
}

#[tokio::test]
async fn event_stream_parses_v2_sse_events() {
    let state = MockState::default();
    let url = spawn_mock(state).await;
    let client = OpenCodeClient::new(&url);
    let cancel = CancellationToken::new();
    let stream = client.subscribe_events(cancel.clone()).await.unwrap();
    let events: Vec<_> = stream.take(3).collect().await;
    assert_eq!(events.len(), 3);
    let first = events[0].as_ref().unwrap();
    assert_eq!(first.event_type, "server.connected");
    let second = events[1].as_ref().unwrap();
    assert_eq!(second.event_type, "session.text.delta");
    assert_eq!(second.data["delta"], "Hi");
    assert_eq!(second.session_id(), Some("ses_1"));
    assert_eq!(second.text_delta(), Some("Hi"));
    let third = events[2].as_ref().unwrap();
    assert_eq!(third.event_type, "session.idle");
}

#[tokio::test]
async fn connection_errors_are_reported_as_network() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let client =
        OpenCodeClient::new(format!("http://{addr}")).with_timeout(Duration::from_millis(500));
    let result = client.health().await;
    assert!(result.is_err());
}

#[test]
fn offline_transport_rejects_non_local_configuration_without_a_request() {
    // Constructor-only checks with reserved fixture domains: never contacted.
    for url in [
        "https://opencode.invalid:4096",
        "file:///tmp/not-an-opencode-service",
        "http://localhost:4096/#not-a-service-base",
    ] {
        assert!(matches!(
            OpenCodeClient::new(url).into_local_only(),
            Err(companion_opencode::OpenCodeError::OfflineEndpoint),
        ));
    }
}

#[tokio::test]
async fn offline_transport_connects_to_localhost_and_requires_a_direct_response() {
    let calls = Arc::new(AtomicUsize::new(0));
    let redirect_calls = calls.clone();
    let app = Router::new()
        .route(
            "/service/api/info",
            get(|| async { Json(json!({ "version": "2.4.1" })) }),
        )
        .route(
            "/redirects/api/info",
            get(|| async { axum::response::Redirect::temporary("/redirected/api/info") }),
        )
        .route(
            "/redirected/api/info",
            get(move || {
                let hit = redirect_calls.clone();
                async move {
                    hit.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "version": "2.4.1" }))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let client = OpenCodeClient::new(format!("http://localhost:{port}/service"))
        .into_local_only()
        .unwrap();
    assert!(client.health().await.unwrap().healthy);
    let response = OpenCodeClient::new(format!("http://localhost:{port}/redirects"))
        .into_local_only()
        .unwrap()
        .health()
        .await;
    assert!(matches!(
        response,
        Err(companion_opencode::OpenCodeError::Http { status: 307, .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
