//! Voice turn orchestration: controller, streaming transcriber, state
//! machine and speak-with-barge-in.
//!
//! [`VoiceController`] turns one captured segment into a [`TurnOutcome`].
//! The emergency check always runs first, directly on the transcript and
//! without any model in the loop: a recognised stop phrase triggers the
//! shared [`EmergencyStop`] latch and short-circuits the turn. Only then
//! does the optional wake-word gate apply.
//!
//! [`StreamingTranscriber`] re-runs ASR over the audio accumulated so far at
//! a fixed cadence, emitting partial transcripts and checking every partial
//! for an emergency phrase, so "detente" stops things mid-utterance rather
//! than at the end of the segment.
//!
//! [`VoiceStateMachine`] tracks PushToTalk / HandsFree turns through the
//! shared protocol states, including barge-in (Speaking → Interrupted →
//! Listening).
//!
//! [`speak_with_barge_in`] ties a [`TtsEngine`] and a [`Playback`] together
//! under one cancellation token.

use std::sync::Arc;

use companion_protocol::{AsrOptions, TtsOptions, VoiceMode, VoiceState};
use companion_security::{match_emergency, EmergencyStop};

use crate::asr::AsrEngine;
use crate::playback::{Playback, PlaybackOutcome};
use crate::tts::TtsEngine;
use crate::wake::{WakeWordMatcher, WakeWordResult};
use crate::VoiceError;

/// What one voice turn produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// A user utterance ready for the planner/LLM. `text` is the wake-word
    /// remainder when a wake matcher stripped a prefix, otherwise the
    /// transcript as recognised.
    UserUtterance {
        text: String,
        language: Option<String>,
    },
    /// An emergency stop phrase matched locally. The latch has already
    /// been triggered; no LLM is consulted for this path.
    Emergency { phrase: String, raw_text: String },
    /// Nothing actionable: empty transcript, or speech that did not start
    /// with the wake word while a wake matcher is enabled.
    Empty,
}

/// Events a streaming transcription can surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    Partial { text: String },
    Final { text: String },
}

fn emergency_outcome(text: &str, emergency: &EmergencyStop) -> Option<TurnOutcome> {
    match_emergency(text).map(|phrase| {
        emergency.trigger(format!("voice: {phrase}"));
        TurnOutcome::Emergency {
            phrase: phrase.to_string(),
            raw_text: text.to_string(),
        }
    })
}

/// Transcribes segments and applies the emergency-first, wake-gated turn
/// policy. Works with any [`AsrEngine`] double, so it is fully testable
/// without hardware.
#[derive(Clone)]
pub struct VoiceController {
    asr: Arc<dyn AsrEngine>,
    wake: Option<WakeWordMatcher>,
}

impl VoiceController {
    pub fn new(asr: Arc<dyn AsrEngine>, wake: Option<WakeWordMatcher>) -> Self {
        Self { asr, wake }
    }

    pub fn asr(&self) -> &Arc<dyn AsrEngine> {
        &self.asr
    }

    /// Transcribe one segment and classify it into a [`TurnOutcome`].
    ///
    /// Order matters: emergency match first (local, no LLM), then wake-word
    /// gating, then the utterance itself.
    pub async fn transcribe_segment(
        &self,
        pcm: &[f32],
        sample_rate: u32,
        options: &AsrOptions,
        emergency: &EmergencyStop,
    ) -> Result<TurnOutcome, VoiceError> {
        let transcript = self.asr.transcribe(pcm, sample_rate, options).await?;
        Ok(self.classify_transcript(transcript, emergency))
    }

    /// Apply the same emergency and wake-word policy to a local decode
    /// prepared during silence. Only call after the turn has actually ended.
    pub fn classify_transcript(
        &self,
        transcript: crate::Transcript,
        emergency: &EmergencyStop,
    ) -> TurnOutcome {
        let text = transcript.text.trim().to_string();
        if text.is_empty() {
            return TurnOutcome::Empty;
        }
        if let Some(outcome) = emergency_outcome(&text, emergency) {
            return outcome;
        }
        if let Some(wake) = &self.wake {
            return match wake.detect(&text) {
                WakeWordResult::Detected { remainder } if !remainder.is_empty() => {
                    TurnOutcome::UserUtterance {
                        text: remainder,
                        language: transcript.language,
                    }
                }
                // Wake word alone (or no wake word): nothing to act on.
                _ => TurnOutcome::Empty,
            };
        }
        TurnOutcome::UserUtterance {
            text,
            language: transcript.language,
        }
    }
}

/// Repeatedly transcribes the audio accumulated so far and reports partial
/// results. Suitable for engines behind a VAD segmenter: callers push
/// captured chunks, collect partials for display, and receive the final
/// [`TurnOutcome`] with the same emergency-first policy as the controller.
pub struct StreamingTranscriber {
    pub asr: Arc<dyn AsrEngine>,
    pub partial_interval_ms: u64,
}

impl StreamingTranscriber {
    pub fn new(asr: Arc<dyn AsrEngine>, partial_interval_ms: u64) -> Self {
        Self {
            asr,
            partial_interval_ms,
        }
    }

    /// Transcribe incrementally over `chunks`.
    ///
    /// After every `partial_interval_ms` worth of accumulated audio (but
    /// never after the final chunk), ASR runs over everything so far: the
    /// partial is checked for an emergency phrase and, when it changed,
    /// handed to `on_partial`. A final full transcription produces the
    /// returned [`TurnOutcome`] through the same emergency-first rule.
    pub async fn transcribe_streaming<F>(
        &self,
        chunks: Vec<Vec<f32>>,
        sample_rate: u32,
        options: &AsrOptions,
        mut on_partial: F,
        emergency: &EmergencyStop,
    ) -> Result<TurnOutcome, VoiceError>
    where
        F: FnMut(&str) + Send,
    {
        if sample_rate == 0 {
            return Err(VoiceError::InvalidInput(
                "sample rate must be greater than zero".to_string(),
            ));
        }
        let interval_samples = (self.partial_interval_ms * sample_rate as u64 / 1000) as usize;
        let mut accumulated: Vec<f32> = Vec::new();
        let mut since_partial: usize = 0;
        let mut last_partial = String::new();
        let last_index = chunks.len().saturating_sub(1);
        for (index, chunk) in chunks.iter().enumerate() {
            accumulated.extend_from_slice(chunk);
            since_partial += chunk.len();
            if index == last_index {
                break;
            }
            if interval_samples > 0 && since_partial >= interval_samples {
                since_partial = 0;
                let partial = self
                    .asr
                    .transcribe(&accumulated, sample_rate, options)
                    .await?;
                let text = partial.text.trim().to_string();
                if let Some(outcome) = emergency_outcome(&text, emergency) {
                    return Ok(outcome);
                }
                if !text.is_empty() && text != last_partial {
                    last_partial = text.clone();
                    on_partial(&text);
                }
            }
        }
        if accumulated.is_empty() {
            return Ok(TurnOutcome::Empty);
        }
        let transcript = self
            .asr
            .transcribe(&accumulated, sample_rate, options)
            .await?;
        let text = transcript.text.trim().to_string();
        if text.is_empty() {
            return Ok(TurnOutcome::Empty);
        }
        if let Some(outcome) = emergency_outcome(&text, emergency) {
            return Ok(outcome);
        }
        Ok(TurnOutcome::UserUtterance {
            text,
            language: transcript.language,
        })
    }
}

/// Inputs to [`VoiceStateMachine::transition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceInput {
    StartListening { mode: VoiceMode },
    SpeechStarted,
    SpeechEnded,
    TranscriptionFinished,
    ThinkingStarted,
    SpeakingStarted,
    SpeakFinished,
    BargeIn,
    Stop,
    Fail,
}

/// Push-to-talk / hands-free voice turn state machine over the protocol
/// [`VoiceState`]s. Invalid transitions are errors and leave the state
/// untouched; convenience methods (`start_listening`, `barge_in`, …) wrap
/// [`VoiceStateMachine::transition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceStateMachine {
    state: VoiceState,
    mode: VoiceMode,
}

impl Default for VoiceStateMachine {
    fn default() -> Self {
        Self::new(VoiceMode::HandsFree)
    }
}

impl VoiceStateMachine {
    pub fn new(mode: VoiceMode) -> Self {
        Self {
            state: VoiceState::Idle,
            mode,
        }
    }

    pub fn state(&self) -> VoiceState {
        self.state
    }

    pub fn mode(&self) -> VoiceMode {
        self.mode
    }

    fn invalid(&self, input: VoiceInput) -> VoiceError {
        VoiceError::InvalidInput(format!(
            "invalid voice transition: {:?} in state {:?} ({:?} mode)",
            input, self.state, self.mode
        ))
    }

    /// Apply one input. Returns the resulting state.
    pub fn transition(&mut self, input: VoiceInput) -> Result<VoiceState, VoiceError> {
        let next = match input {
            VoiceInput::StartListening { mode } => match self.state {
                VoiceState::Idle
                | VoiceState::Listening
                | VoiceState::Interrupted
                | VoiceState::Error => {
                    self.mode = mode;
                    VoiceState::Listening
                }
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::SpeechStarted => match self.state {
                VoiceState::Listening => VoiceState::Capturing,
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::SpeechEnded => match self.state {
                VoiceState::Capturing => VoiceState::Transcribing,
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::TranscriptionFinished | VoiceInput::ThinkingStarted => match self.state {
                VoiceState::Capturing | VoiceState::Transcribing | VoiceState::Thinking => {
                    VoiceState::Thinking
                }
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::SpeakingStarted => match self.state {
                VoiceState::Thinking => VoiceState::Speaking,
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::SpeakFinished => match self.state {
                VoiceState::Speaking => match self.mode {
                    // Hands-free resumes listening; push-to-talk waits for
                    // the next explicit press.
                    VoiceMode::HandsFree => VoiceState::Listening,
                    VoiceMode::PushToTalk => VoiceState::Idle,
                },
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::BargeIn => match self.state {
                VoiceState::Speaking => {
                    // Pass through Interrupted, then listen again for the
                    // interrupting utterance.
                    self.state = VoiceState::Interrupted;
                    VoiceState::Listening
                }
                _ => return Err(self.invalid(input)),
            },
            VoiceInput::Stop => VoiceState::Idle,
            VoiceInput::Fail => VoiceState::Error,
        };
        self.state = next;
        Ok(next)
    }

    pub fn start_listening(&mut self, mode: VoiceMode) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::StartListening { mode })
    }

    pub fn speech_started(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::SpeechStarted)
    }

    pub fn speech_ended(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::SpeechEnded)
    }

    pub fn final_transcript(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::TranscriptionFinished)
    }

    pub fn thinking(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::ThinkingStarted)
    }

    pub fn speaking_started(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::SpeakingStarted)
    }

    pub fn speak_finished(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::SpeakFinished)
    }

    /// Speaking → Interrupted → Listening in one call.
    pub fn barge_in(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::BargeIn)
    }

    pub fn stop(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::Stop)
    }

    pub fn fail(&mut self) -> Result<VoiceState, VoiceError> {
        self.transition(VoiceInput::Fail)
    }
}

/// Synthesise `text` and play it, aborting cleanly when `cancel` fires
/// (the barge-in token). A token cancelled before synthesis returns
/// [`PlaybackOutcome::Interrupted`] without speaking; cancellation during
/// playback is surfaced by the [`Playback`] engine itself. Never panics on
/// the cancellation path.
pub async fn speak_with_barge_in(
    tts: &dyn TtsEngine,
    playback: &dyn Playback,
    text: &str,
    options: &TtsOptions,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<PlaybackOutcome, VoiceError> {
    if cancel.is_cancelled() {
        return Ok(PlaybackOutcome::Interrupted);
    }
    let clip = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(PlaybackOutcome::Interrupted),
        result = tts.synthesize(text, options) => result?,
    };
    if cancel.is_cancelled() {
        return Ok(PlaybackOutcome::Interrupted);
    }
    playback.play(clip, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::{ScriptedAsr, Transcript};
    use crate::playback::MockPlayback;
    use crate::tts::MockTts;
    use companion_protocol::VoiceMode;
    use std::time::Duration;

    fn pcm(ms: u64) -> Vec<f32> {
        vec![0.1; (16000 * ms / 1000) as usize]
    }

    fn controller(texts: &[&str], wake: bool) -> VoiceController {
        let asr = ScriptedAsr::from_texts(texts.iter().map(|s| s.to_string()).collect());
        VoiceController::new(Arc::new(asr), wake.then(|| WakeWordMatcher::new(None)))
    }

    #[tokio::test]
    async fn emergency_phrase_triggers_latch_before_anything_else() {
        let controller = controller(&["¡Detente!"], true);
        let emergency = EmergencyStop::new();
        let outcome = controller
            .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
            .await
            .unwrap();
        assert_eq!(
            outcome,
            TurnOutcome::Emergency {
                phrase: "detente".to_string(),
                raw_text: "¡Detente!".to_string(),
            }
        );
        assert!(emergency.is_triggered());
        assert_eq!(emergency.reason().as_deref(), Some("voice: detente"));
    }

    #[tokio::test]
    async fn emergency_only_matches_whole_utterance() {
        let controller = controller(&["detente un momento y abre notas"], false);
        let emergency = EmergencyStop::new();
        let outcome = controller
            .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
            .await
            .unwrap();
        assert!(
            matches!(outcome, TurnOutcome::UserUtterance { .. }),
            "got {outcome:?}"
        );
        assert!(!emergency.is_triggered());
    }

    #[tokio::test]
    async fn wake_word_gates_utterances_without_it() {
        let controller = controller(&["abre las notas", "oye companion abre las notas"], true);
        let emergency = EmergencyStop::new();
        let first = controller
            .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
            .await
            .unwrap();
        assert_eq!(first, TurnOutcome::Empty);
        let second = controller
            .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
            .await
            .unwrap();
        assert_eq!(
            second,
            TurnOutcome::UserUtterance {
                text: "abre las notas".to_string(),
                language: None
            }
        );
    }

    #[tokio::test]
    async fn wake_word_alone_is_empty_and_no_matcher_passes_text_through() {
        let gated = controller(&["oye companion"], true);
        let emergency = EmergencyStop::new();
        assert_eq!(
            gated
                .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
                .await
                .unwrap(),
            TurnOutcome::Empty
        );
        let open = controller(&["abre las notas"], false);
        assert_eq!(
            open.transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
                .await
                .unwrap(),
            TurnOutcome::UserUtterance {
                text: "abre las notas".to_string(),
                language: None
            }
        );
    }

    #[tokio::test]
    async fn empty_transcript_is_empty_outcome() {
        let controller = controller(&["  "], false);
        let emergency = EmergencyStop::new();
        assert_eq!(
            controller
                .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
                .await
                .unwrap(),
            TurnOutcome::Empty
        );
    }

    #[tokio::test]
    async fn language_is_carried_into_the_utterance() {
        let asr = ScriptedAsr::new(vec![Transcript::new("hola", Some("es".to_string()), 100)]);
        let controller = VoiceController::new(Arc::new(asr), None);
        let emergency = EmergencyStop::new();
        let outcome = controller
            .transcribe_segment(&pcm(100), 16000, &AsrOptions::default(), &emergency)
            .await
            .unwrap();
        assert_eq!(
            outcome,
            TurnOutcome::UserUtterance {
                text: "hola".to_string(),
                language: Some("es".to_string())
            }
        );
    }

    #[tokio::test]
    async fn streaming_emits_partials_in_order_then_final() {
        let asr = ScriptedAsr::from_texts(vec![
            "hola".to_string(),
            "hola mundo".to_string(),
            "hola mundo abre notas".to_string(),
        ]);
        let transcriber = StreamingTranscriber::new(Arc::new(asr.clone()), 400);
        let partials = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = partials.clone();
        let chunks: Vec<Vec<f32>> = (0..5).map(|_| pcm(200)).collect();
        let emergency = EmergencyStop::new();
        let outcome = transcriber
            .transcribe_streaming(
                chunks,
                16000,
                &AsrOptions::default(),
                move |text: &str| sink.lock().unwrap().push(text.to_string()),
                &emergency,
            )
            .await
            .unwrap();
        assert_eq!(
            partials.lock().unwrap().clone(),
            vec!["hola".to_string(), "hola mundo".to_string()]
        );
        assert_eq!(
            outcome,
            TurnOutcome::UserUtterance {
                text: "hola mundo abre notas".to_string(),
                language: None
            }
        );
        assert_eq!(asr.call_count(), 3);
        assert!(!emergency.is_triggered());
    }

    #[tokio::test]
    async fn streaming_emergency_partial_stops_immediately() {
        let asr = ScriptedAsr::from_texts(vec![
            "detente".to_string(),
            "esto nunca deberia transcribirse".to_string(),
        ]);
        let transcriber = StreamingTranscriber::new(Arc::new(asr.clone()), 400);
        let chunks: Vec<Vec<f32>> = (0..5).map(|_| pcm(200)).collect();
        let emergency = EmergencyStop::new();
        let outcome = transcriber
            .transcribe_streaming(chunks, 16000, &AsrOptions::default(), |_| {}, &emergency)
            .await
            .unwrap();
        assert!(
            matches!(outcome, TurnOutcome::Emergency { .. }),
            "got {outcome:?}"
        );
        assert!(emergency.is_triggered());
        // One partial call only: the final transcription never ran.
        assert_eq!(asr.call_count(), 1);
    }

    #[tokio::test]
    async fn streaming_short_audio_skips_partials() {
        let asr = ScriptedAsr::from_texts(vec!["directo".to_string()]);
        let transcriber = StreamingTranscriber::new(Arc::new(asr.clone()), 5000);
        let outcome = transcriber
            .transcribe_streaming(
                vec![pcm(100)],
                16000,
                &AsrOptions::default(),
                |_| panic!("no partial expected"),
                &EmergencyStop::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            outcome,
            TurnOutcome::UserUtterance {
                text: "directo".to_string(),
                language: None
            }
        );
        assert_eq!(asr.call_count(), 1);
    }

    #[tokio::test]
    async fn streaming_empty_chunks_is_empty_without_asr() {
        let asr = ScriptedAsr::from_texts(vec![]);
        let transcriber = StreamingTranscriber::new(Arc::new(asr.clone()), 400);
        let outcome = transcriber
            .transcribe_streaming(
                vec![vec![], vec![]],
                16000,
                &AsrOptions::default(),
                |_| {},
                &EmergencyStop::new(),
            )
            .await
            .unwrap();
        assert_eq!(outcome, TurnOutcome::Empty);
        assert_eq!(asr.call_count(), 0);
    }

    fn to_speaking(machine: &mut VoiceStateMachine, mode: VoiceMode) {
        machine.start_listening(mode).unwrap();
        machine.speech_started().unwrap();
        machine.speech_ended().unwrap();
        machine.final_transcript().unwrap();
        machine.speaking_started().unwrap();
    }

    #[test]
    fn hands_free_full_turn_flow() {
        let mut machine = VoiceStateMachine::new(VoiceMode::HandsFree);
        assert_eq!(machine.state(), VoiceState::Idle);
        assert_eq!(
            machine.start_listening(VoiceMode::HandsFree).unwrap(),
            VoiceState::Listening
        );
        assert_eq!(machine.speech_started().unwrap(), VoiceState::Capturing);
        assert_eq!(machine.speech_ended().unwrap(), VoiceState::Transcribing);
        assert_eq!(machine.final_transcript().unwrap(), VoiceState::Thinking);
        assert_eq!(machine.speaking_started().unwrap(), VoiceState::Speaking);
        // Hands-free goes back to listening after speaking.
        assert_eq!(machine.speak_finished().unwrap(), VoiceState::Listening);
    }

    #[test]
    fn push_to_talk_returns_to_idle_after_speaking() {
        let mut machine = VoiceStateMachine::new(VoiceMode::PushToTalk);
        to_speaking(&mut machine, VoiceMode::PushToTalk);
        assert_eq!(machine.speak_finished().unwrap(), VoiceState::Idle);
    }

    #[test]
    fn barge_in_goes_speaking_through_interrupted_to_listening() {
        let mut machine = VoiceStateMachine::new(VoiceMode::HandsFree);
        to_speaking(&mut machine, VoiceMode::HandsFree);
        assert_eq!(machine.barge_in().unwrap(), VoiceState::Listening);
        assert_eq!(machine.mode(), VoiceMode::HandsFree);
    }

    #[test]
    fn invalid_transitions_error_and_keep_state() {
        let mut machine = VoiceStateMachine::new(VoiceMode::HandsFree);
        assert!(machine.speech_started().is_err());
        assert_eq!(machine.state(), VoiceState::Idle);
        machine.start_listening(VoiceMode::HandsFree).unwrap();
        assert!(machine.speaking_started().is_err());
        assert!(machine.barge_in().is_err());
        assert_eq!(machine.state(), VoiceState::Listening);
    }

    #[test]
    fn stop_and_fail_are_recoverable() {
        let mut machine = VoiceStateMachine::new(VoiceMode::HandsFree);
        to_speaking(&mut machine, VoiceMode::HandsFree);
        assert_eq!(machine.stop().unwrap(), VoiceState::Idle);
        to_speaking(&mut machine, VoiceMode::HandsFree);
        assert_eq!(machine.fail().unwrap(), VoiceState::Error);
        // Recovery from Error is allowed.
        assert_eq!(
            machine.start_listening(VoiceMode::HandsFree).unwrap(),
            VoiceState::Listening
        );
        assert_eq!(machine.stop().unwrap(), VoiceState::Idle);
    }

    #[test]
    fn transition_api_matches_convenience_methods() {
        let mut machine = VoiceStateMachine::new(VoiceMode::HandsFree);
        machine
            .transition(VoiceInput::StartListening {
                mode: VoiceMode::HandsFree,
            })
            .unwrap();
        machine.transition(VoiceInput::SpeechStarted).unwrap();
        machine.transition(VoiceInput::ThinkingStarted).unwrap();
        assert_eq!(machine.state(), VoiceState::Thinking);
    }

    #[tokio::test]
    async fn speak_with_barge_in_plays_to_completion() {
        let tts = MockTts::new();
        let playback = MockPlayback::new();
        let outcome = speak_with_barge_in(
            &tts,
            &playback,
            "hola",
            &TtsOptions::default(),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(outcome, PlaybackOutcome::Finished);
        assert_eq!(tts.recorded_texts(), vec!["hola".to_string()]);
        assert_eq!(playback.play_count(), 1);
    }

    #[tokio::test]
    async fn speak_with_barge_in_pre_cancelled_token_skips_speech() {
        let tts = MockTts::new();
        let playback = MockPlayback::new();
        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let outcome = speak_with_barge_in(&tts, &playback, "hola", &TtsOptions::default(), token)
            .await
            .unwrap();
        assert_eq!(outcome, PlaybackOutcome::Interrupted);
        assert!(tts.recorded_texts().is_empty());
        assert_eq!(playback.play_count(), 0);
    }

    #[tokio::test]
    async fn speak_with_barge_in_mid_playback_cancellation_interrupts() {
        let tts = MockTts::new();
        let playback = MockPlayback::with_duration(Duration::from_secs(30));
        let token = tokio_util::sync::CancellationToken::new();
        let canceller = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            canceller.cancel();
        });
        let outcome = speak_with_barge_in(&tts, &playback, "hola", &TtsOptions::default(), token)
            .await
            .unwrap();
        assert_eq!(outcome, PlaybackOutcome::Interrupted);
        assert_eq!(playback.play_count(), 1);
    }
}
