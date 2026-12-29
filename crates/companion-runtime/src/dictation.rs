//! Composer dictation and spoken answers backed by the local Hex service
//! (see `hex.rs`). The composer mic uses scope "composer"; Live Mode's
//! ask_user uses scope "question" and waits for a short voice phrase.

use std::sync::Arc;
use std::time::{Duration, Instant};

use companion_protocol::{new_id, CompanionEvent};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{hex, Companion, PendingQuestion, RuntimeError, RuntimeResult};

#[derive(Default)]
pub(crate) struct DictationState {
    /// Protects a new capture from late startup and finish responses.
    generation: u64,
    pub active: bool,
    /// "composer" or "question".
    pub scope: String,
    pub capture: Option<hex::HexCapture>,
    pub cancel: Option<CancellationToken>,
    pub heartbeat: Option<tokio::task::JoinHandle<()>>,
    pub partials: Option<tokio::task::JoinHandle<()>>,
}

fn dictation_event(
    scope: &str,
    active: bool,
    partial: String,
    final_text: Option<String>,
    error: Option<String>,
) -> CompanionEvent {
    CompanionEvent::Dictation {
        active,
        partial,
        final_text,
        error,
        scope: Some(scope.to_string()),
    }
}

impl Companion {
    pub async fn hex_status(&self) -> hex::HexStatus {
        hex::status().await
    }

    /// Start composer dictation through Hex.
    pub async fn dictation_start(self: &Arc<Self>) -> RuntimeResult<()> {
        self.dictation_start_scoped("composer").await
    }

    /// Start dictation through Hex. Launches an installed Hex in the
    /// background if it isn't running and waits for its local API.
    pub async fn dictation_start_scoped(self: &Arc<Self>, scope: &str) -> RuntimeResult<()> {
        self.start_scoped_dictation(scope).await.map(|_| ())
    }

    async fn start_scoped_dictation(self: &Arc<Self>, scope: &str) -> RuntimeResult<u64> {
        self.await_audio_ready().await?;
        let generation = self.reset_dictation_capture(None).await;
        self.require_audio_enabled()?;
        let mut endpoint = hex::discover_endpoint();
        if endpoint.is_none() {
            if !hex::is_installed() {
                return Err("Hex isn't installed. Get it at https://anoma.ly/hex/ to dictate with your microphone.".into());
            }
            hex::launch_installed().map_err(RuntimeError::Message)?;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                self.require_audio_enabled()?;
                if self.dictation.lock().await.generation != generation {
                    return Err("dictation startup was cancelled".into());
                }
                if let Some(found) = hex::discover_endpoint() {
                    endpoint = Some(found);
                    break;
                }
            }
            if endpoint.is_none() {
                return Err(
                    "Hex is starting but its local API is not ready yet — try again in a moment."
                        .into(),
                );
            }
        }
        let endpoint = endpoint.expect("checked above");
        let caps = hex::capabilities(&endpoint).await.unwrap_or_default();
        if !caps.capture && !caps.partials {
            return Err(
                "This Hex version can't record captures. Update Hex from https://anoma.ly/hex/."
                    .into(),
            );
        }
        // If Hex was just launched it may still be warming up its model;
        // retry "busy/loading" briefly.
        let mut capture = None;
        let mut last_err = String::new();
        for attempt in 0..8 {
            self.require_audio_enabled()?;
            if self.dictation.lock().await.generation != generation {
                return Err("dictation startup was cancelled".into());
            }
            match hex::start_capture(&endpoint, "OpenDive").await {
                Ok(found) => {
                    capture = Some(found);
                    break;
                }
                Err(err) => {
                    last_err = err;
                    if attempt < 7 && (last_err.contains("loading") || last_err.contains("busy")) {
                        tokio::time::sleep(Duration::from_millis(600)).await;
                        continue;
                    }
                    break;
                }
            }
        }
        let Some(capture) = capture else {
            return Err(last_err.into());
        };
        let mut state = self.dictation.lock().await;
        if state.generation != generation || self.emergency.is_triggered() {
            drop(state);
            // The local service may already have opened its microphone.
            hex::cancel_capture(&capture.endpoint, &capture).await;
            return Err("dictation startup was cancelled".into());
        }
        let scope_owned = scope.to_string();
        let cancel = CancellationToken::new();
        let (partial_tx, mut partial_rx) = mpsc::channel::<String>(32);
        let partial_ep = endpoint.clone();
        let partial_cap = capture.clone();
        let partial_cancel = cancel.clone();
        let owner = Arc::downgrade(self);
        let forward_cancel = cancel.clone();
        let partials = tokio::spawn(async move {
            // Keep the HTTP stream and the forwarder in one worker. Aborting
            // it also drops a request still waiting for its first response.
            let stream = hex::stream_partials(partial_ep, partial_cap, partial_cancel, partial_tx);
            let forward = async {
                while let Some(text) = partial_rx.recv().await {
                    let Some(owner) = owner.upgrade() else { break };
                    let state = owner.dictation.lock().await;
                    if state.generation != generation
                        || !state.active
                        || owner.emergency.is_triggered()
                    {
                        break;
                    }
                    owner
                        .events
                        .publish(dictation_event(&state.scope, true, text, None, None));
                }
            };
            tokio::select! {
                biased;
                _ = forward_cancel.cancelled() => {},
                _ = async { tokio::join!(stream, forward); } => {},
            }
        });
        let hb_ep = endpoint.clone();
        let hb_cap = capture.clone();
        let hb_cancel = cancel.clone();
        let owner = Arc::downgrade(self);
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = hb_cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {
                        if let Err(code) = hex::heartbeat(&hb_ep, &hb_cap).await {
                            if code.starts_with("dictation-") || code.contains("cancelled") || code.contains("microphone") {
                                let Some(owner) = owner.upgrade() else { break };
                                let mut state = owner.dictation.lock().await;
                                if state.generation != generation || !state.active || owner.emergency.is_triggered() {
                                    break;
                                }
                                state.active = false;
                                hb_cancel.cancel();
                                owner.events.publish(dictation_event(
                                    &state.scope,
                                    false,
                                    String::new(),
                                    None,
                                    Some("Hex stopped listening".into()),
                                ));
                                break;
                            }
                        }
                    }
                }
            }
        });
        state.active = true;
        state.scope = scope_owned;
        state.capture = Some(capture);
        state.cancel = Some(cancel);
        state.heartbeat = Some(heartbeat);
        state.partials = Some(partials);
        self.events
            .publish(dictation_event(scope, true, String::new(), None, None));
        Ok(generation)
    }

    /// Finish the Hex capture and return the final transcript.
    pub async fn dictation_stop(self: &Arc<Self>) -> RuntimeResult<String> {
        self.stop_scoped_dictation(None).await
    }

    async fn stop_scoped_dictation(
        self: &Arc<Self>,
        expected_generation: Option<u64>,
    ) -> RuntimeResult<String> {
        let (capture, generation, scope) = {
            let mut state = self.dictation.lock().await;
            if !state.active || expected_generation.is_some_and(|id| id != state.generation) {
                return Ok(String::new());
            }
            state.active = false;
            // Keep a handle in state while finishing so an emergency or
            // replacement can still cancel the capture and its workers.
            let Some(capture) = state.capture.clone() else {
                return Ok(String::new());
            };
            (capture, state.generation, state.scope.clone())
        };
        // Include the end of the last word unless Stop supersedes the request.
        tokio::time::sleep(Duration::from_millis(250)).await;
        if self.emergency.is_triggered() || self.dictation.lock().await.generation != generation {
            return Ok(String::new());
        }
        let result = hex::finish_capture(&capture.endpoint, &capture).await;
        let mut state = self.dictation.lock().await;
        if state.generation != generation || self.emergency.is_triggered() {
            return Ok(String::new());
        }
        state.capture = None;
        if let Some(cancel) = state.cancel.take() {
            cancel.cancel();
        }
        if let Some(heartbeat) = state.heartbeat.take() {
            heartbeat.abort();
        }
        if let Some(partials) = state.partials.take() {
            partials.abort();
        }
        match result {
            Ok(transcript) => {
                self.events.publish(dictation_event(
                    &scope,
                    false,
                    String::new(),
                    Some(transcript.clone()),
                    None,
                ));
                Ok(transcript)
            }
            Err(err) => {
                self.events.publish(dictation_event(
                    &scope,
                    false,
                    String::new(),
                    None,
                    Some(err.clone()),
                ));
                Err(err.into())
            }
        }
    }

    /// Discard the current Hex capture.
    pub async fn dictation_cancel(&self) -> RuntimeResult<()> {
        self.reset_dictation_capture(None).await;
        Ok(())
    }

    async fn reset_dictation_capture(&self, expected_generation: Option<u64>) -> u64 {
        let (capture, cancel, heartbeat, partials, scope, generation) = {
            let mut state = self.dictation.lock().await;
            if expected_generation.is_some_and(|id| id != state.generation) {
                return state.generation;
            }
            state.generation = state.generation.wrapping_add(1);
            state.active = false;
            let scope = if state.scope.is_empty() {
                "composer".to_string()
            } else {
                state.scope.clone()
            };
            let capture = state.capture.take();
            let cancel = state.cancel.take();
            let heartbeat = state.heartbeat.take();
            let partials = state.partials.take();
            (
                capture,
                cancel,
                heartbeat,
                partials,
                scope,
                state.generation,
            )
        };
        if let Some(c) = &cancel {
            c.cancel();
        }
        if let Some(h) = heartbeat {
            h.abort();
        }
        if let Some(p) = partials {
            p.abort();
        }
        if let Some(capture) = capture {
            hex::cancel_capture(&capture.endpoint, &capture).await;
            let state = self.dictation.lock().await;
            if state.generation == generation {
                self.events
                    .publish(dictation_event(&scope, false, String::new(), None, None));
            }
        }
        generation
    }

    fn publish_question(
        &self,
        active: bool,
        question_id: &str,
        question: &str,
        position: (Option<i32>, Option<i32>),
        answer: Option<String>,
        error: Option<String>,
    ) {
        self.events.publish(CompanionEvent::AgentQuestion {
            active,
            question_id: question_id.to_string(),
            question: question.to_string(),
            x: position.0,
            y: position.1,
            answer,
            error,
        });
    }

    /// A planner can display a question, but cannot activate a microphone.
    pub async fn ask_user_question(
        self: &Arc<Self>,
        question: String,
        cancel: CancellationToken,
    ) -> RuntimeResult<String> {
        self.ask_question(question, cancel, false).await
    }

    /// Explicit spoken request, used for the opt-in manual hardware check.
    pub async fn ask_user_voice(
        self: &Arc<Self>,
        question: String,
        cancel: CancellationToken,
    ) -> RuntimeResult<String> {
        self.ask_question(question, cancel, true).await
    }

    async fn ask_question(
        self: &Arc<Self>,
        question: String,
        cancel: CancellationToken,
        voice_requested: bool,
    ) -> RuntimeResult<String> {
        self.require_audio_enabled()?;
        let activation = self.emergency.activation();
        let question_id = new_id("q");
        let anchor = self.backend.active_window().await.ok().flatten().map(|w| {
            (
                w.bounds.x + w.bounds.width / 2,
                w.bounds.y + w.bounds.height / 2,
            )
        });
        let (x, y) = match anchor {
            Some((ax, ay)) => (Some(ax), Some(ay)),
            None => (None, None),
        };
        let (answer_tx, mut answer_rx) = oneshot::channel::<String>();
        let (microphone_tx, mut microphone_rx) = oneshot::channel();
        {
            let mut pending = self
                .broker
                .question_answer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if pending.is_some() {
                return Err("a different question is already awaiting an answer".into());
            }
            *pending = Some(PendingQuestion {
                id: question_id.clone(),
                answer: answer_tx,
                microphone: (!voice_requested).then_some(microphone_tx),
            });
        }
        let mut events_rx = self.events.subscribe();
        self.publish_question(true, &question_id, &question, (x, y), None, None);
        let stopped = async {
            let mut emergency = self.emergency.subscribe();
            let _ = emergency
                .wait_for(|active| *active || self.emergency.activation() != activation)
                .await;
        };
        let expires = tokio::time::sleep(Duration::from_secs(90));
        tokio::pin!(stopped, expires);
        let typed_result = |typed: Result<String, oneshot::error::RecvError>| match typed {
            Ok(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
            _ => Err("question was dismissed".into()),
        };
        let outcome = 'input: {
            if !voice_requested {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break 'input Err("emergency stop while waiting for an answer".into()),
                    _ = cancel.cancelled() => break 'input Err("cancelled while waiting for an answer".into()),
                    typed = &mut answer_rx => break 'input typed_result(typed),
                    _ = &mut expires => break 'input Err("no answer before the question expired".into()),
                    consent = &mut microphone_rx => {
                        if consent.is_err() {
                            break 'input Err("voice capture was not authorized".into());
                        }
                    }
                }
            }
            let generation = match self.start_scoped_dictation("question").await {
                Ok(generation) => generation,
                Err(_)
                    if self.emergency.is_triggered()
                        || self.emergency.activation() != activation
                        || cancel.is_cancelled() =>
                {
                    break 'input Err("cancelled while opening the question microphone".into());
                }
                Err(err) if voice_requested => {
                    break 'input Err(format!("voice answer unavailable: {err}"))
                }
                Err(err) => {
                    // A missing device or Hex failure does not close the
                    // question; the same user can still respond by keyboard.
                    self.publish_question(
                        true,
                        &question_id,
                        &question,
                        (x, y),
                        None,
                        Some(format!("Voice answer unavailable: {err}")),
                    );
                    break 'input tokio::select! {
                        biased;
                        _ = &mut stopped => Err("emergency stop while waiting for an answer".into()),
                        _ = cancel.cancelled() => Err("cancelled while waiting for an answer".into()),
                        typed = &mut answer_rx => typed_result(typed),
                        _ = &mut expires => Err("no answer before the question expired".into()),
                    };
                }
            };
            let started = Instant::now();
            // The deadline must not be postponed by rapidly arriving partials.
            let answer_window = Duration::from_secs(6);
            let mut tick = tokio::time::interval(Duration::from_millis(120));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_text = String::new();
            let mut last_change = Instant::now();
            let outcome: Result<String, String> = loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break Err("emergency stop while waiting for the voice answer".into()),
                    _ = cancel.cancelled() => break Err("cancelled while waiting for the voice answer".into()),
                    _ = &mut expires => break Err("question expired before a voice answer".into()),
                    typed = &mut answer_rx => break typed_result(typed),
                    _ = tick.tick() => {
                        if self.dictation.lock().await.generation != generation {
                            break Err("the question microphone was replaced".into());
                        }
                        let partials_went_quiet = !last_text.trim().is_empty()
                            && last_change.elapsed() >= Duration::from_millis(1200);
                        if partials_went_quiet || started.elapsed() >= answer_window {
                            // Text and Stop remain usable while Hex transcribes.
                            // A question must not wait on the longer composer timeout.
                            break tokio::select! {
                                biased;
                                _ = &mut stopped => Err("emergency stop while transcribing the voice answer".into()),
                                _ = cancel.cancelled() => Err("cancelled while transcribing the voice answer".into()),
                                _ = &mut expires => Err("question expired while transcribing the voice answer".into()),
                                typed = &mut answer_rx => typed_result(typed),
                                finished = tokio::time::timeout(
                                    Duration::from_secs(12),
                                    self.stop_scoped_dictation(Some(generation)),
                                ) => match finished {
                                    Ok(Ok(text)) if companion_security::match_emergency(&text).is_some() => {
                                        self.emergency.trigger("spoken stop while answering a question");
                                        Err("emergency stop while answering the question".into())
                                    }
                                    Ok(Ok(text)) if !text.trim().is_empty() => Ok(text.trim().to_string()),
                                    Ok(Ok(_)) => Err("I couldn't hear an answer".into()),
                                    Ok(Err(err)) => Err(err.to_string()),
                                    Err(_) => Err("Hex did not finish transcribing the voice answer".into()),
                                }
                            };
                        }
                    }
                    item = events_rx.recv() => {
                        if let Ok(envelope) = item {
                            if let CompanionEvent::Dictation {
                                scope: Some(scope),
                                active,
                                partial,
                                error,
                                ..
                            } = envelope.event
                            {
                                if scope == "question" {
                                    if active && partial != last_text {
                                        last_text = partial;
                                        last_change = Instant::now();
                                    } else if !active {
                                        if let Some(err) = error {
                                            break Err(err);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            };
            // Do not stop a newer, unrelated composer capture.
            self.reset_dictation_capture(Some(generation)).await;
            outcome
        };
        self.clear_pending_question(&question_id);
        let outcome = if self.emergency.is_triggered() || self.emergency.activation() != activation
        {
            Err("emergency stop while answering the question".into())
        } else if cancel.is_cancelled() {
            Err("cancelled while answering the question".into())
        } else {
            outcome
        };
        match outcome {
            Ok(answer) => {
                self.publish_question(
                    false,
                    &question_id,
                    &question,
                    (x, y),
                    Some(answer.clone()),
                    None,
                );
                Ok(answer)
            }
            Err(message) => {
                self.publish_question(
                    false,
                    &question_id,
                    &question,
                    (x, y),
                    None,
                    Some(message.clone()),
                );
                Err(message.into())
            }
        }
    }

    fn clear_pending_question(&self, question_id: &str) {
        let mut pending = self
            .broker
            .question_answer
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if pending
            .as_ref()
            .is_some_and(|question| question.id == question_id)
        {
            *pending = None;
        }
    }

    pub(crate) fn pending_question_id(&self) -> Option<String> {
        self.broker
            .question_answer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|question| question.id.clone())
    }

    /// Authorize Hex for this displayed question only. Stale or repeated
    /// clicks cannot start a second capture or affect another question.
    pub fn start_question_microphone(&self, question_id: &str) -> RuntimeResult<()> {
        self.require_audio_enabled()?;
        let mut pending = self
            .broker
            .question_answer
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(question) = pending
            .as_mut()
            .filter(|question| question.id == question_id)
        else {
            return Err("the question is no longer active".into());
        };
        let sender = question
            .microphone
            .take()
            .ok_or("this question already received a microphone request")?;
        sender
            .send(())
            .map_err(|_| RuntimeError::Message("the question is no longer active".into()))
    }

    /// Provide a typed answer bound to the question shown in the UI.
    pub fn answer_live_question_for(&self, question_id: &str, text: String) -> RuntimeResult<()> {
        self.submit_question_answer(Some(question_id), text)
    }

    /// Test and local runtime helper; app callers must provide a question ID.
    pub async fn answer_live_question(&self, text: String) -> RuntimeResult<()> {
        self.submit_question_answer(None, text)
    }

    /// Answer only the displayed question ID (used by the voice bridge).
    pub fn answer_question_by_id(&self, question_id: &str, text: String) -> RuntimeResult<()> {
        self.submit_question_answer(Some(question_id), text)
    }

    fn submit_question_answer(&self, question_id: Option<&str>, text: String) -> RuntimeResult<()> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err("answer is empty".into());
        }
        let question = {
            let mut guard = self
                .broker
                .question_answer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(id) = question_id {
                if !guard.as_ref().is_some_and(|question| question.id == id) {
                    return Err("the question is no longer active".into());
                }
            }
            guard.take()
        };
        let Some(question) = question else {
            return Err("there is no active Live question to answer".into());
        };
        question
            .answer
            .send(text)
            .map_err(|_| RuntimeError::Message("the question is no longer active".into()))
    }
}
