//! Composer dictation and spoken answers backed by the local Hex service
//! (see `hex.rs`). The composer mic uses scope "composer"; Live Mode's
//! ask_user uses scope "question" and waits for a short voice phrase.

use std::sync::Arc;
use std::time::{Duration, Instant};

use companion_protocol::{new_id, CompanionEvent};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{hex, Companion, RuntimeError, RuntimeResult};

#[derive(Default)]
pub(crate) struct DictationState {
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
        let stop = self.emergency.subscribe();
        if self.emergency.is_triggered() {
            return Err("Unlock OpenDive before starting dictation".into());
        }
        let _ = self.dictation_cancel().await;
        let mut endpoint = hex::discover_endpoint();
        if endpoint.is_none() {
            if !hex::is_installed() {
                return Err("Hex isn't installed. Get it at https://anoma.ly/hex/ to dictate with your microphone.".into());
            }
            hex::launch_installed().map_err(RuntimeError::Message)?;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(400)).await;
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
            if stop.has_changed().unwrap_or(true) {
                return Err("Dictation startup interrupted".into());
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
        let scope_owned = scope.to_string();
        let cancel = CancellationToken::new();
        let (partial_tx, mut partial_rx) = mpsc::channel::<String>(32);
        let partial_ep = endpoint.clone();
        let partial_cap = capture.clone();
        let partial_cancel = cancel.clone();
        let stream_task = tokio::spawn(async move {
            hex::stream_partials(partial_ep, partial_cap, partial_cancel, partial_tx).await;
        });
        let forward_events = self.events.clone();
        let forward_cancel = cancel.clone();
        let forward_scope = scope_owned.clone();
        let partials = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = forward_cancel.cancelled() => break,
                    item = partial_rx.recv() => match item {
                        Some(text) => {
                            forward_events.publish(dictation_event(
                                &forward_scope,
                                true,
                                text,
                                None,
                                None,
                            ));
                        }
                        None => break,
                    },
                }
            }
            stream_task.abort();
        });
        let hb_ep = endpoint.clone();
        let hb_cap = capture.clone();
        let hb_cancel = cancel.clone();
        let hb_events = self.events.clone();
        let hb_scope = scope_owned.clone();
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = hb_cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {
                        if let Err(code) = hex::heartbeat(&hb_ep, &hb_cap).await {
                            if code.starts_with("dictation-") || code.contains("cancelled") || code.contains("microphone") {
                                hb_cancel.cancel();
                                hb_events.publish(dictation_event(
                                    &hb_scope,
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
        {
            let mut state = self.dictation.lock().await;
            if stop.has_changed().unwrap_or(true) {
                drop(state);
                cancel.cancel();
                hex::cancel_capture(&endpoint, &capture).await;
                return Err("Dictation startup interrupted".into());
            }
            state.active = true;
            state.scope = scope_owned.clone();
            state.capture = Some(capture);
            state.cancel = Some(cancel);
            state.heartbeat = Some(heartbeat);
            state.partials = Some(partials);
        }
        self.events
            .publish(dictation_event(scope, true, String::new(), None, None));
        Ok(())
    }

    /// Finish the Hex capture and return the final transcript.
    pub async fn dictation_stop(self: &Arc<Self>) -> RuntimeResult<String> {
        let (capture, cancel, heartbeat, partials, scope) = {
            let mut state = self.dictation.lock().await;
            let was_active = state.active;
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
            if !was_active && capture.is_none() {
                return Ok(String::new());
            }
            (capture, cancel, heartbeat, partials, scope)
        };
        let Some(capture) = capture else {
            return Ok(String::new());
        };
        // Hex's own shortcut keeps 200 ms after release; ours waits 250 ms so
        // the last word said as the stop was pressed is included.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let result = hex::finish_capture(&capture.endpoint, &capture).await;
        if let Some(c) = &cancel {
            c.cancel();
        }
        if let Some(h) = heartbeat {
            h.abort();
        }
        if let Some(p) = partials {
            p.abort();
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
        let (capture, cancel, heartbeat, partials, scope) = {
            let mut state = self.dictation.lock().await;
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
            (capture, cancel, heartbeat, partials, scope)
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
            self.events
                .publish(dictation_event(&scope, false, String::new(), None, None));
        }
        Ok(())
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

    /// Ask the user a short question in Live Mode: the HUD shows the question
    /// next to the agent cursor and the answer is captured with Hex dictation
    /// (speak a short phrase, pause and it is sent) or by `answer_live_question`.
    pub async fn ask_user_voice(
        self: &Arc<Self>,
        question: String,
        cancel: CancellationToken,
    ) -> RuntimeResult<String> {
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
        {
            let mut pending = self
                .broker
                .question_answer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *pending = Some((question_id.clone(), answer_tx));
        }
        let mut events_rx = self.events.subscribe();
        // Keep the existing microphone and VAD when the user is already
        // speaking to Live. A second Hex capture would compete for audio.
        let hands_free = {
            let voice = self.voice.lock().await;
            voice.active && voice.mode == Some(companion_protocol::VoiceMode::HandsFree)
        };
        let mut hex_active = false;
        let mut starting = !hands_free
            && !cancel.is_cancelled()
            && !self.emergency().is_triggered()
            && !self.dictation.lock().await.active;
        let open = self.dictation_start_scoped("question");
        tokio::pin!(open);
        let unavailable = (!hands_free).then(|| "Type an answer".into());
        self.publish_question(true, &question_id, &question, (x, y), None, unavailable);
        let started = Instant::now();
        let mut recording_since = started;
        let mut clock = tokio::time::interval(Duration::from_millis(120));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let silence = Duration::from_millis(u64::from(
            self.config().voice.end_silence_ms.clamp(500, 2200),
        ));
        let mut last_text = String::new();
        let mut last_change = Instant::now();
        let mut heard = false;
        let outcome: Result<String, String> = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    break Err("cancelled while waiting for the voice answer".into());
                }
                typed = &mut answer_rx => {
                    match typed {
                        Ok(text) if !text.trim().is_empty() => break Ok(text.trim().to_string()),
                        _ => break Err("question was dismissed".into()),
                    }
                }
                result = &mut open, if starting => {
                    starting = false;
                    if result.is_ok() {
                        recording_since = Instant::now();
                        hex_active = true;
                        self.publish_question(true, &question_id, &question, (x, y), None, None);
                    }
                }
                item = events_rx.recv(), if hex_active => {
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
                                if active {
                                    if partial != last_text {
                                        last_text = partial;
                                        last_change = Instant::now();
                                        if !last_text.trim().is_empty() {
                                            heard = true;
                                        }
                                    }
                                } else if error.is_some() {
                                    hex_active = false;
                                    self.publish_question(true, &question_id, &question, (x, y),
                                        None, Some("Voice input unavailable".into()));
                                }
                            }
                        }
                    }
                }
                _ = clock.tick() => {
                    if self.emergency().is_triggered() {
                        break Err("emergency stop while waiting for the voice answer".into());
                    }
                    if started.elapsed() >= Duration::from_secs(60) {
                        break Err("timed out waiting for an answer".into());
                    }
                    if !hex_active {
                        continue;
                    }
                    let partials_went_quiet = heard
                        && !last_text.trim().is_empty()
                        && last_change.elapsed() >= silence;
                    if partials_went_quiet || recording_since.elapsed() >= Duration::from_secs(10) {
                        hex_active = false;
                        match self.dictation_stop().await {
                            Ok(transcript) if !transcript.trim().is_empty() => {
                                if let Some(phrase) = companion_security::match_emergency(&transcript) {
                                    self.emergency().trigger(format!("voice: {phrase}"));
                                    break Err("emergency stop while answering".into());
                                }
                                break Ok(transcript.trim().to_string());
                            }
                            _ => self.publish_question(
                                true, &question_id, &question, (x, y), None,
                                Some("Voice input unavailable".into()),
                            ),
                        }
                    }
                }
            }
        };
        self.clear_pending_question(&question_id);
        let owns_capture = hex_active && self.dictation.lock().await.scope == "question";
        if owns_capture && self.pending_question_id().is_none() {
            let _ = self.dictation_cancel().await;
        }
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
            .map(|(id, _)| id == question_id)
            .unwrap_or(false)
        {
            *pending = None;
        }
    }

    pub(crate) fn pending_question_id(&self) -> Option<String> {
        self.broker.question_answer.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().map(|(id, _)| id.clone())
    }

    /// Provide the answer to the active Live question without the microphone
    /// (useful when no microphone is available or for accessibility).
    pub async fn answer_live_question(&self, text: String) -> RuntimeResult<()> {
        let id = self.pending_question_id().ok_or("no active question")?;
        self.answer_question_by_id(&id, text)
    }

    pub fn answer_question_by_id(&self, id: &str, text: String) -> RuntimeResult<()> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err("answer is empty".into());
        }
        let pending = {
            let mut guard = self
                .broker
                .question_answer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take_if(|(pending_id, _)| pending_id.as_str() == id)
        };
        let Some((_, sender)) = pending else {
            return Err("there is no active Live question to answer".into());
        };
        sender
            .send(text)
            .map_err(|_| RuntimeError::Message("the question is no longer active".into()))?;
        Ok(())
    }
}
