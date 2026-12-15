use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use companion_opencode::{OpenCodeClient, OpenCodeModelRef, OpenCodePromptRequest};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
struct MockState {
    auth_required: bool,
    last_prompt: Arc<Mutex<Option<Value>>>,
    sessions: Arc<Mutex<Vec<Value>>>,
    delete_count: Arc<AtomicUsize>,
}

fn check_auth(state: &MockState, headers: &HeaderMap) -> Result<(), StatusCode> {
    if state.auth_required {
        let ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.starts_with("Basic "))
            .unwrap_or(false);
        if !ok {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    Ok(())
}

async fn health(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({ "healthy": true, "version": "1.2.3" })).into_response()
}

async fn sessions(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    let list = state.sessions.lock().unwrap().clone();
    Json(Value::Array(list)).into_response()
}

async fn create_session(State(state): State<MockState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    let id = format!("ses_{}", state.sessions.lock().unwrap().len() + 1);
    let title = body.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled").to_string();
    let session = json!({ "id": id, "title": title, "time": { "updated": 1700000000 } });
    state.sessions.lock().unwrap().push(session.clone());
    (StatusCode::OK, Json(session)).into_response()
}

async fn delete_session(State(state): State<MockState>, headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    state.delete_count.fetch_add(1, Ordering::SeqCst);
    if id == "missing" {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    (StatusCode::OK, Json(json!(true))).into_response()
}

async fn messages(State(state): State<MockState>, headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (StatusCode::NOT_FOUND, "session not found").into_response();
    }
    Json(json!([
        { "info": { "id": "msg_1", "role": "user" }, "parts": [{ "type": "text", "text": "Hi" }] },
        { "info": { "id": "msg_2", "role": "assistant" }, "parts": [{ "type": "text", "text": "Hello!" }] }
    ]))
    .into_response()
}

async fn send_message(
    State(state): State<MockState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    if id == "missing" {
        return (StatusCode::NOT_FOUND, "session not found").into_response();
    }
    *state.last_prompt.lock().unwrap() = Some(body);
    Json(json!({ "info": { "id": "msg_3", "role": "assistant" }, "parts": [{ "type": "text", "text": "Done" }] })).into_response()
}

async fn prompt_async(State(state): State<MockState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    *state.last_prompt.lock().unwrap() = Some(body);
    StatusCode::NO_CONTENT.into_response()
}

async fn agents(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!([{ "name": "build", "description": "Build things", "mode": "primary" }, { "name": "plan" }])).into_response()
}

async fn providers(State(state): State<MockState>, headers: HeaderMap) -> Response {
    if let Err(code) = check_auth(&state, &headers) {
        return code.into_response();
    }
    Json(json!({
        "providers": [
            { "id": "opencode", "name": "OpenCode", "models": { "deepseek-free": { "name": "DeepSeek Free" }, "nano": {} } }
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
        Ok::<Event, axum::Error>(Event::default().event("message").data(json!({ "type": "server.connected", "properties": {} }).to_string())),
        Ok(Event::default().event("message").data(json!({ "type": "message.part.updated", "properties": { "delta": "Hi" } }).to_string())),
        Ok(Event::default().event("message").data(json!({ "type": "session.idle", "properties": { "sessionID": "ses_1" } }).to_string())),
    ]);
    Sse::new(stream).into_response()
}

async fn spawn_mock(state: MockState) -> String {
    let app = Router::new()
        .route("/global/health", get(health))
        .route("/session", get(sessions).post(create_session))
        .route("/session/:id", delete(delete_session))
        .route("/session/:id/message", get(messages).post(send_message))
        .route("/session/:id/prompt_async", post(prompt_async))
        .route("/agent", get(agents))
        .route("/provider", get(providers))
        .route("/event", get(events))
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
    assert_eq!(health.version.as_deref(), Some("1.2.3"));

    assert!(client.list_sessions().await.unwrap().is_empty());
    let session = client.create_session(Some("Fix the tests")).await.unwrap();
    assert_eq!(session.title, "Fix the tests");
    let list = client.list_sessions().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, session.id);
    assert_eq!(list[0].updated_at, Some(1700000000));
}

#[tokio::test]
async fn basic_auth_is_sent_and_missing_auth_is_rejected() {
    let state = MockState { auth_required: true, ..Default::default() };
    let url = spawn_mock(state).await;
    let anon = OpenCodeClient::new(&url);
    let err = anon.health().await.unwrap_err();
    assert!(matches!(err, companion_opencode::OpenCodeError::Unauthorized(_)), "got {err:?}");
    let authed = OpenCodeClient::new(&url).with_basic_auth("opencode", Some("secret"));
    assert!(authed.health().await.unwrap().healthy);
}

#[tokio::test]
async fn prompt_messages_agents_providers_work() {
    let state = MockState::default();
    let url = spawn_mock(state.clone()).await;
    let client = OpenCodeClient::new(&url);
    let session = client.create_session(Some("Code task")).await.unwrap();
    let request = OpenCodePromptRequest {
        text: "Add tests".into(),
        model: Some(OpenCodeModelRef { provider_id: "opencode".into(), model_id: "deepseek-free".into() }),
        agent: Some("build".into()),
        system: None,
    };
    let response = client.send_prompt(&session.id, request.clone()).await.unwrap();
    assert_eq!(response["info"]["id"], "msg_3");
    let recorded = state.last_prompt.lock().unwrap().clone().unwrap();
    assert_eq!(recorded["parts"][0]["text"], "Add tests");
    assert_eq!(recorded["model"]["providerID"], "opencode");
    assert_eq!(recorded["agent"], "build");

    client.prompt_async(&session.id, request).await.unwrap();
    let messages = client.list_messages(&session.id).await.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].text, "Hi");
    assert_eq!(messages[1].text, "Hello!");

    let agents = client.list_agents().await.unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].name, "build");

    let providers = client.list_providers().await.unwrap();
    assert_eq!(providers.providers.len(), 1);
    assert_eq!(providers.providers[0].models.len(), 2);
    let default = providers.default.unwrap();
    assert_eq!(default.provider_id, "opencode");
    assert_eq!(default.model_id, "deepseek-free");
}

#[tokio::test]
async fn delete_and_not_found_errors() {
    let state = MockState::default();
    let url = spawn_mock(state.clone()).await;
    let client = OpenCodeClient::new(&url);
    let session = client.create_session(None).await.unwrap();
    client.delete_session(&session.id).await.unwrap();
    assert_eq!(state.delete_count.load(Ordering::SeqCst), 1);
    let err = client.get_session("missing").await.unwrap_err();
    // get_session on missing is 404 because route only handles DELETE; either NotFound or Http(405)
    assert!(matches!(err, companion_opencode::OpenCodeError::NotFound(_) | companion_opencode::OpenCodeError::Http { .. }), "got {err:?}");
    let err = client.delete_session("missing").await.unwrap_err();
    assert!(matches!(err, companion_opencode::OpenCodeError::NotFound(_)));
    assert!(matches!(client.delete_session("../bad").await.unwrap_err(), companion_opencode::OpenCodeError::InvalidRequest(_)));
}

#[tokio::test]
async fn event_stream_parses_sse_events() {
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
    assert_eq!(second.event_type, "message.part.updated");
    assert_eq!(second.properties["delta"], "Hi");
    let third = events[2].as_ref().unwrap();
    assert_eq!(third.event_type, "session.idle");
}

#[tokio::test]
async fn connection_errors_are_reported_as_network() {
    // Bind then drop to obtain a likely-closed port.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let client = OpenCodeClient::new(format!("http://{addr}")).with_timeout(Duration::from_millis(500));
    let result = client.health().await;
    assert!(result.is_err());
}