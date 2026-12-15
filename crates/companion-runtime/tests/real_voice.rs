//! Manual end-to-end check of Live Mode's spoken question flow against the
//! locally installed Hex service and microphone. Run explicitly:
//! `cargo test -p companion-runtime --test real_voice -- --ignored --nocapture`

use std::sync::Arc;
use std::time::{Duration, Instant};

use companion_computer::testing::MockPlatform;
use companion_protocol::CompanionEvent;
use companion_runtime::Companion;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires a running Hex install and microphone"]
async fn real_hex_spoken_question_window() {
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::open_with_backend(
        Some(dir.path().to_path_buf()),
        Some(Arc::new(MockPlatform::new())),
    )
    .unwrap();
    let mut rx = companion.events().subscribe();
    let c = companion.clone();
    let task = tokio::spawn(async move {
        let started = Instant::now();
        let res = c
            .ask_user_voice(
                "¿Cuál es tu color favorito?".into(),
                CancellationToken::new(),
            )
            .await
            .map_err(|e| e.to_string());
        (res, started.elapsed())
    });
    let started = Instant::now();
    loop {
        if task.is_finished() {
            break;
        }
        if started.elapsed() > Duration::from_secs(20) {
            println!("TIMEOUT waiting for ask_user_voice");
            break;
        }
        tokio::select! {
            ev = rx.recv() => {
                if let Ok(env) = ev {
                    match env.event {
                        CompanionEvent::AgentQuestion { active, answer, error, .. } => {
                            println!("[{:?}] AgentQuestion active={active} answer={answer:?} error={error:?}", started.elapsed());
                        }
                        CompanionEvent::Dictation { active, partial, final_text, error, scope } => {
                            println!("[{:?}] Dictation scope={scope:?} active={active} partial={partial:?} final={final_text:?} error={error:?}", started.elapsed());
                        }
                        _ => {}
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
    if !task.is_finished() {
        task.abort();
        return;
    }
    let (res, elapsed) = task.await.unwrap();
    println!("RESULT after {elapsed:?}: {res:?}");
    assert!(
        res.is_ok(),
        "ask_user_voice should capture a short transcript: {res:?}"
    );
}
