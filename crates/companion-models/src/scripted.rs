//! Scripted test providers.
//!
//! These are deliberately *not* production backends: `ScriptedProvider`
//! replays canned event sequences (for tests and benchmarks) and
//! `FailingProvider` fails every operation with a fixed error. They are
//! public so downstream crates' tests can drive the router/runtime against
//! a deterministic fake without a network.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use companion_protocol::{FinishReason, ModelInfo, ProviderKind};
use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::error::ProviderError;
use crate::provider::ModelProvider;
use crate::types::{ChatRequest, ChatStream, StreamEvent};

struct ScriptedInner {
    scripts: Mutex<VecDeque<Result<Vec<StreamEvent>, ProviderError>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

/// A deterministic provider that replays scripted responses.
///
/// Each `chat_stream` call pops the next scripted result: `Ok(events)`
/// becomes a stream of those events, `Err(..)` is returned from the call
/// itself. Every request is recorded and can be inspected afterwards.
/// Cancellation replaces the remaining events with a single
/// `Done { finish_reason: Cancelled }`.
#[derive(Clone)]
pub struct ScriptedProvider {
    id: String,
    kind: ProviderKind,
    local: bool,
    models: Vec<ModelInfo>,
    inner: Arc<ScriptedInner>,
}

impl std::fmt::Debug for ScriptedProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedProvider")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("local", &self.local)
            .field("models", &self.models.len())
            .field(
                "recorded_requests",
                &self.inner.requests.lock().map(|r| r.len()).unwrap_or(0),
            )
            .finish()
    }
}

impl ScriptedProvider {
    /// A provider with no models and the given queue of scripted responses.
    pub fn new(
        id: impl Into<String>,
        local: bool,
        scripts: Vec<Result<Vec<StreamEvent>, ProviderError>>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: ProviderKind::Custom,
            local,
            models: Vec::new(),
            inner: Arc::new(ScriptedInner {
                scripts: Mutex::new(scripts.into()),
                requests: Mutex::new(Vec::new()),
            }),
        }
    }

    /// A provider that answers every chat with one text delta and a stop.
    pub fn text(id: impl Into<String>, local: bool, text: impl Into<String>) -> Self {
        Self::new(
            id,
            local,
            vec![Ok(vec![
                StreamEvent::TextDelta(text.into()),
                StreamEvent::done(FinishReason::Stop),
            ])],
        )
    }

    /// Builder: set the wire kind reported by this provider.
    pub fn with_kind(mut self, kind: ProviderKind) -> Self {
        self.kind = kind;
        self
    }

    /// Builder: set the models `list_models` returns.
    pub fn with_models(mut self, models: Vec<ModelInfo>) -> Self {
        self.models = models;
        self
    }

    /// Queue another scripted response after construction.
    pub fn push_script(&self, script: Result<Vec<StreamEvent>, ProviderError>) {
        if let Ok(mut queue) = self.inner.scripts.lock() {
            queue.push_back(script);
        }
    }

    /// Every request received so far, in order.
    pub fn recorded_requests(&self) -> Vec<ChatRequest> {
        self.inner
            .requests
            .lock()
            .map(|r| r.clone())
            .unwrap_or_default()
    }

    /// How many requests have been received so far.
    pub fn request_count(&self) -> usize {
        self.inner.requests.lock().map(|r| r.len()).unwrap_or(0)
    }
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ProviderKind {
        self.kind
    }

    fn local(&self) -> bool {
        self.local
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.models.clone())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        if let Ok(mut requests) = self.inner.requests.lock() {
            requests.push(request);
        }
        let script = self
            .inner
            .scripts
            .lock()
            .ok()
            .and_then(|mut queue| queue.pop_front())
            .ok_or_else(|| {
                ProviderError::Unsupported(format!(
                    "scripted provider '{}' has no scripted responses left",
                    self.id
                ))
            })?;
        let events = script?;
        let state = ScriptedState {
            events: events.into(),
            cancel,
            finished: false,
        };
        Ok(futures_util::stream::unfold(state, |mut st| async move {
            if st.finished {
                return None;
            }
            if st.cancel.is_cancelled() {
                st.finished = true;
                st.events.clear();
                return Some((Ok(StreamEvent::done(FinishReason::Cancelled)), st));
            }
            st.events.pop_front().map(|event| (Ok(event), st))
        })
        .boxed())
    }

    async fn health(&self) -> Result<bool, ProviderError> {
        Ok(true)
    }
}

struct ScriptedState {
    events: VecDeque<StreamEvent>,
    cancel: CancellationToken,
    finished: bool,
}

/// A provider whose every operation fails with the same error.
///
/// Used to exercise error paths (and by `build_providers` as the placeholder
/// returned alongside a configuration error).
#[derive(Debug, Clone)]
pub struct FailingProvider {
    id: String,
    kind: ProviderKind,
    local: bool,
    error: ProviderError,
}

impl FailingProvider {
    pub fn new(id: impl Into<String>, error: ProviderError) -> Self {
        Self {
            id: id.into(),
            kind: ProviderKind::Custom,
            local: false,
            error,
        }
    }

    /// A provider that fails as if it were unreachable.
    pub fn unavailable(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(id, ProviderError::Network(message.into()))
    }

    pub fn with_kind(mut self, kind: ProviderKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_local(mut self, local: bool) -> Self {
        self.local = local;
        self
    }

    /// The error every operation fails with.
    pub fn error(&self) -> &ProviderError {
        &self.error
    }
}

#[async_trait]
impl ModelProvider for FailingProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ProviderKind {
        self.kind
    }

    fn local(&self) -> bool {
        self.local
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Err(self.error.clone())
    }

    async fn chat_stream(
        &self,
        _request: ChatRequest,
        _cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        Err(self.error.clone())
    }

    async fn probe(&self, _model: &str) -> Result<crate::types::CapabilityReport, ProviderError> {
        Err(self.error.clone())
    }

    async fn health(&self) -> Result<bool, ProviderError> {
        Err(self.error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ChatTurn;
    use companion_protocol::{FinishReason as FR, TokenUsage};

    async fn chat_err(provider: &ScriptedProvider) -> ProviderError {
        match provider
            .chat_stream(request(), CancellationToken::new())
            .await
        {
            Ok(_) => panic!("expected an error, got a stream"),
            Err(err) => err,
        }
    }

    fn request() -> ChatRequest {
        ChatRequest::new("scripted-model", vec![ChatTurn::user("hi")])
    }

    #[tokio::test]
    async fn replays_scripted_events_and_records_requests() {
        let provider =
            ScriptedProvider::text("fake", true, "hello").with_kind(ProviderKind::Ollama);
        assert_eq!(provider.id(), "fake");
        assert_eq!(provider.kind(), ProviderKind::Ollama);
        assert!(provider.local());
        let mut stream = provider
            .chat_stream(request(), CancellationToken::new())
            .await
            .unwrap();
        let mut events = Vec::new();
        while let Some(item) = futures_util::StreamExt::next(&mut stream).await {
            events.push(item.unwrap());
        }
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta("hello".into()),
                StreamEvent::done(FR::Stop)
            ]
        );
        assert_eq!(provider.request_count(), 1);
        assert_eq!(provider.recorded_requests()[0].model, "scripted-model");
    }

    #[tokio::test]
    async fn scripted_error_is_returned_from_the_call() {
        let provider = ScriptedProvider::new(
            "fake",
            false,
            vec![Err(ProviderError::Unauthorized("nope".into()))],
        );
        let err = chat_err(&provider).await;
        assert!(matches!(err, ProviderError::Unauthorized(_)));
        // Queue exhausted now.
        let err = chat_err(&provider).await;
        assert!(matches!(err, ProviderError::Unsupported(_)), "{err:?}");
    }

    #[tokio::test]
    async fn cancellation_replaces_remaining_events() {
        let provider = ScriptedProvider::new(
            "fake",
            true,
            vec![Ok(vec![
                StreamEvent::TextDelta("a".into()),
                StreamEvent::TextDelta("b".into()),
                StreamEvent::Usage(TokenUsage {
                    input_tokens: 1,
                    output_tokens: 1,
                }),
                StreamEvent::done(FR::Stop),
            ])],
        );
        let token = CancellationToken::new();
        let mut stream = provider
            .chat_stream(request(), token.clone())
            .await
            .unwrap();
        let first = futures_util::StreamExt::next(&mut stream)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first, StreamEvent::TextDelta("a".into()));
        token.cancel();
        let second = futures_util::StreamExt::next(&mut stream)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second, StreamEvent::done(FR::Cancelled));
        assert!(futures_util::StreamExt::next(&mut stream).await.is_none());
    }

    #[tokio::test]
    async fn failing_provider_always_errors() {
        let provider = FailingProvider::unavailable("dead", "connection refused");
        assert!(matches!(
            provider.list_models().await.unwrap_err(),
            ProviderError::Network(_)
        ));
        assert!(matches!(
            provider.health().await.unwrap_err(),
            ProviderError::Network(_)
        ));
        assert!(matches!(
            provider.probe("m").await.unwrap_err(),
            ProviderError::Network(_)
        ));
        match provider
            .chat_stream(request(), CancellationToken::new())
            .await
        {
            Err(ProviderError::Network(_)) => {}
            Ok(_) => panic!("unexpected Ok stream from failing provider"),
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_models_returns_configured_models_and_probe_uses_them() {
        let info = ModelInfo {
            reference: companion_protocol::ModelRef::new("fake", "vision-1"),
            name: "vision-1".into(),
            context_window: None,
            capabilities: companion_protocol::ModelCapabilities {
                text: true,
                streaming: true,
                tool_calling: true,
                vision: true,
                audio_input: false,
                audio_output: false,
                structured_output: false,
                reasoning: false,
            },
            local: true,
            free: Some(true),
            quantization: None,
            memory_gb: None,
            notes: None,
            source: Some("builtin".into()),
        };
        let provider = ScriptedProvider::new("fake", true, vec![]).with_models(vec![info]);
        let report = provider.probe("vision-1").await.unwrap();
        assert!(report.reachable && report.probed && report.vision && report.tool_calling);
        assert!(provider.health().await.unwrap());
    }
}
