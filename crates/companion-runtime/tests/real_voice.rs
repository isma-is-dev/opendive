//! Opt-in hardware check. Start Hex with its local capture API enabled, then
//! run `cargo test -p companion-runtime --test real_voice -- --ignored --nocapture`.
//! Speak "the color is blue" when prompted; no transcript is printed or stored
//! by this test. Desktop actions use the in-memory backend.

use std::sync::Arc;
use std::time::{Duration, Instant};

use companion_computer::testing::MockPlatform;
use companion_protocol::CompanionEvent;
use companion_runtime::Companion;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Evidence {
    question_id: Option<String>,
    listening: bool,
    completed: bool,
    closed: bool,
}

impl Evidence {
    fn observe(&mut self, event: CompanionEvent) {
        match event {
            CompanionEvent::AgentQuestion {
                active: true,
                question_id,
                ..
            } => self.question_id = Some(question_id),
            CompanionEvent::Dictation {
                active,
                scope: Some(scope),
                final_text,
                error: None,
                ..
            } if scope == "question" && self.question_id.is_some() => {
                if active && !self.listening {
                    self.listening = true;
                    println!("Listening. Say: The color is blue.");
                } else if !active {
                    self.completed = final_text.is_some_and(|text| !text.trim().is_empty());
                }
            }
            CompanionEvent::AgentQuestion {
                active: false,
                question_id,
                answer: Some(_),
                error: None,
                ..
            } if self.question_id.as_deref() == Some(&question_id) => self.closed = true,
            _ => {}
        }
    }
}

#[tokio::test]
#[ignore = "requires an operator, a running Hex install and a physical microphone"]
async fn real_hex_spoken_question_window() {
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();

    let status = companion.hex_status().await;
    assert!(
        status.running && status.capture,
        "Start Hex and enable its local capture API before running this manual check."
    );
    let started = Instant::now();
    let cancel = CancellationToken::new();
    let mut rx = companion.events().subscribe();
    let mut evidence = Evidence::default();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        let prompt = companion.ask_user_voice("What color is it?".into(), cancel.clone());
        tokio::pin!(prompt);
        loop {
            tokio::select! {
                result = &mut prompt => break result,
                event = rx.recv() => {
                    match event {
                        Ok(event) => evidence.observe(event.event),
                        Err(_) => break Err("voice event stream ended or lost events".into()),
                    }
                }
            }
        }
    })
    .await;

    // Always close any outstanding capture; a timed-out capture is not a pass.
    cancel.cancel();
    companion.dictation_cancel().await.unwrap();
    while let Ok(event) = rx.try_recv() {
        evidence.observe(event.event);
    }
    let answer = result
        .expect(
            "no completed voice answer within 30 seconds; verify Hex and microphone permissions",
        )
        .unwrap_or_else(|_| {
            panic!("Hex did not capture a voice answer; verify the selected audio input")
        });
    assert!(
        evidence.listening && evidence.completed && evidence.closed,
        "expected the question to open, listen, finish dictation, and close"
    );
    assert!(
        answer
            .split(|c: char| !c.is_alphabetic())
            .any(|word| word.eq_ignore_ascii_case("blue")),
        "the expected word was not recognized; retry after verifying language and mic level"
    );
    println!(
        "Heard the test phrase through Hex in {:?}",
        started.elapsed()
    );
}
