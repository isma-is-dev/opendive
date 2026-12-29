use std::sync::Arc;

use async_trait::async_trait;
use companion_computer::testing::{MockPlatform, MockWindow};
use companion_computer::{
    ExecuteOptions, ExecutionStatus, Executor, ScreenText, ScreenTextBlock, ScreenTextReader,
};
use companion_events::EventBus;
use companion_platform::PlatformBackend;
use companion_protocol::{
    new_id, Action, ActionEnvelope, CaptureRequest, CompanionEvent, GrantScope, ObservationToken,
    Rect, TaskBudget, TaskTransition,
};
use companion_security::{
    AuthContext, ConfirmationOutcome, EmergencyStop, PermissionEngine, PolicyConfig,
};
use companion_task::TaskRegistry;
use tokio_util::sync::CancellationToken;

struct DummyReader;

#[async_trait]
impl ScreenTextReader for DummyReader {
    async fn read(&self, _frame: &companion_protocol::ScreenFrame) -> Result<ScreenText, String> {
        Ok(ScreenText {
            text: "Hello from OCR".into(),
            blocks: vec![ScreenTextBlock {
                text: "Hello from OCR".into(),
                rect: Rect::new(10, 20, 100, 20),
                confidence: Some(0.9),
            }],
            engine: "dummy".into(),
            duration_ms: 1,
        })
    }
}

struct Harness {
    backend: Arc<MockPlatform>,
    permissions: Arc<PermissionEngine>,
    emergency: EmergencyStop,
    executor: Executor,
}

fn harness() -> Harness {
    harness_with(PolicyConfig::default())
}

fn harness_with(policy: PolicyConfig) -> Harness {
    let backend = Arc::new(MockPlatform::new());
    let permissions = Arc::new(PermissionEngine::new(policy));
    let emergency = EmergencyStop::new();
    let executor = Executor::new(backend.clone(), permissions.clone(), emergency.clone());
    Harness {
        backend,
        permissions,
        emergency,
        executor,
    }
}

fn ctx() -> AuthContext {
    AuthContext::session("ses_test")
}

fn envelope(action: Action) -> ActionEnvelope {
    ActionEnvelope {
        action_id: new_id("act"),
        task_id: new_id("task"),
        generation: 0,
        issued_at_unix_ms: companion_protocol::now_unix_ms(),
        action,
        observation: None,
        expected_window_id: None,
    }
}

#[tokio::test]
async fn allowed_read_only_action_executes_and_publishes_events() {
    let h = harness();
    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_events(bus);
    let outcome = executor
        .execute(
            &ctx(),
            &envelope(Action::ListWindows),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert_eq!(outcome.status, ExecutionStatus::Completed);
    assert!(outcome.executed);
    assert!(outcome.data.as_array().unwrap().len() >= 2);
    let mut saw_result = false;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, CompanionEvent::TaskActionResult { ok: true, .. }) {
            saw_result = true;
        }
    }
    assert!(saw_result, "expected a TaskActionResult event");
}

#[tokio::test]
async fn sensitive_action_requires_specific_confirmation_and_never_executes() {
    let h = harness();
    let action = Action::SendMessage {
        channel: "email".into(),
        recipient: "jane@example.com".into(),
        text: "secret plans".into(),
    };
    let outcome = h
        .executor
        .execute(&ctx(), &envelope(action), ExecuteOptions::default())
        .await;
    assert!(!outcome.ok);
    assert!(!outcome.executed);
    match &outcome.status {
        ExecutionStatus::ConfirmationRequired { .. } => {}
        other => panic!("expected confirmation, got {other:?}"),
    }
    let req = outcome.confirmation.expect("confirmation request");
    assert!(req.summary.contains("jane@example.com"));
    assert!(req.consequences.contains("jane@example.com"));
    assert_eq!(h.permissions.pending_confirmation_count(), 1);
}

#[tokio::test]
async fn one_time_confirmation_allows_exactly_one_execution() {
    let h = harness();
    let action = Action::CloseWindow { window_id: 200 };
    let env = envelope(action);
    let first = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    let req = first.confirmation.expect("confirmation required");
    let outcome = h
        .permissions
        .resolve_confirmation(&req.id, true, Some(GrantScope::Once), None)
        .unwrap();
    assert!(matches!(outcome, ConfirmationOutcome::Approved { .. }));
    let second = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    assert!(second.ok, "second execute failed: {:?}", second.status);
    assert!(second.executed);
    let windows = h.backend.windows().await.unwrap();
    assert!(windows.iter().all(|w| w.id != 200));
    let third = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    assert!(matches!(
        third.status,
        ExecutionStatus::ConfirmationRequired { .. }
    ));
}

#[tokio::test]
async fn emergency_stop_blocks_actions_immediately() {
    let h = harness();
    h.emergency.trigger("voice: para");
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::ListWindows),
            ExecuteOptions::default(),
        )
        .await;
    assert!(!outcome.ok);
    assert!(!outcome.executed);
    assert!(matches!(outcome.status, ExecutionStatus::Cancelled { .. }));
    h.emergency.clear();
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::ListWindows),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok);
}

#[tokio::test]
async fn stale_generation_is_rejected_by_executor() {
    let h = harness();
    let registry = Arc::new(TaskRegistry::new());
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_task_registry(registry.clone());
    let handle = registry.create("ses_test", "objective", TaskBudget::default());
    let task_id = handle.id().await;
    handle
        .transition(TaskTransition::BeginObservation)
        .await
        .unwrap();
    handle
        .transition(TaskTransition::BeginPlanning)
        .await
        .unwrap();
    handle
        .transition(TaskTransition::BeginExecution)
        .await
        .unwrap();
    let old_gen = handle.generation().await;
    let mut env = envelope(Action::ListWindows);
    env.task_id = task_id.clone();
    env.generation = old_gen;
    handle
        .transition(TaskTransition::Interrupt {
            reason: "new objective".into(),
        })
        .await
        .unwrap();
    let outcome = executor
        .execute(&ctx().with_task(&task_id), &env, ExecuteOptions::default())
        .await;
    assert!(!outcome.ok);
    assert!(!outcome.executed);
    match outcome.status {
        ExecutionStatus::StaleGeneration { .. } => {}
        other => panic!("expected stale generation, got {other:?}"),
    }
}

#[tokio::test]
async fn stale_observation_is_rejected_before_input_injection() {
    let h = harness();
    let env = ActionEnvelope {
        action_id: new_id("act"),
        task_id: new_id("task"),
        generation: 0,
        issued_at_unix_ms: 0,
        action: Action::Click {
            x: 10,
            y: 10,
            button: companion_protocol::MouseButton::Left,
            count: 1,
        },
        observation: Some(ObservationToken {
            frame_hash: "stale-hash".into(),
            active_window_id: Some(100),
            captured_at_unix_ms: 0,
        }),
        expected_window_id: Some(100),
    };
    let outcome = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    assert!(!outcome.ok);
    assert!(!outcome.executed);
    assert!(matches!(
        outcome.status,
        ExecutionStatus::StaleObservation { .. }
    ));
    assert!(
        h.backend.input_log().is_empty(),
        "no input must be injected on stale observation"
    );
}

#[tokio::test]
async fn fresh_observation_executes_click_and_reports_new_token() {
    let h = harness();
    let frame = h
        .backend
        .capture_screen(&CaptureRequest::default())
        .await
        .unwrap();
    let env = ActionEnvelope {
        action_id: new_id("act"),
        task_id: new_id("task"),
        generation: 0,
        issued_at_unix_ms: 0,
        action: Action::Click {
            x: 42,
            y: 24,
            button: companion_protocol::MouseButton::Left,
            count: 1,
        },
        observation: Some(ObservationToken {
            frame_hash: frame.content_hash.clone(),
            active_window_id: Some(100),
            captured_at_unix_ms: frame.captured_at_unix_ms,
        }),
        expected_window_id: Some(100),
    };
    let outcome = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert!(h
        .backend
        .input_log()
        .iter()
        .any(|l| l.contains("click") && l.contains("42,24")));
    let after = outcome.observation_after.expect("observation after");
    assert!(!after.frame_hash.is_empty());
    assert_eq!(after.active_window_id, Some(100));
}

#[tokio::test]
async fn foreground_window_change_aborts_planned_action() {
    let h = harness();
    let frame = h
        .backend
        .capture_screen(&CaptureRequest::default())
        .await
        .unwrap();
    let env = ActionEnvelope {
        action_id: new_id("act"),
        task_id: new_id("task"),
        generation: 0,
        issued_at_unix_ms: 0,
        action: Action::TypeText {
            text: "hello".into(),
        },
        observation: Some(ObservationToken {
            frame_hash: frame.content_hash.clone(),
            active_window_id: Some(100),
            captured_at_unix_ms: frame.captured_at_unix_ms,
        }),
        expected_window_id: Some(999),
    };
    let outcome = h
        .executor
        .execute(&ctx(), &env, ExecuteOptions::default())
        .await;
    assert!(!outcome.ok);
    assert!(matches!(
        outcome.status,
        ExecutionStatus::ContextChanged { .. }
    ));
    assert!(h.backend.input_log().is_empty());
}

#[tokio::test]
async fn denied_action_is_denied_without_confirmation() {
    let h = harness();
    let outside = if cfg!(windows) {
        "C:\\Windows\\System32\\drivers\\etc\\hosts"
    } else {
        "/etc/hosts"
    };
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::DeleteFile {
                path: outside.into(),
                permanent: true,
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(!outcome.ok);
    assert!(!outcome.executed);
    assert!(matches!(outcome.status, ExecutionStatus::Denied { .. }));
    assert!(outcome.confirmation.is_none());
}

#[tokio::test]
async fn move_file_policy_and_verification_work() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("a.txt");
    let to = dir.path().join("b.txt");
    std::fs::write(&from, "hello").unwrap();
    let h = harness_with(PolicyConfig {
        allow_move_files: true,
        ..Default::default()
    });
    let c = AuthContext::session("ses_test")
        .with_working_directory(dir.path().to_string_lossy().to_string());
    let outcome = h
        .executor
        .execute(
            &c,
            &envelope(Action::MoveFile {
                from: from.to_string_lossy().into(),
                to: to.to_string_lossy().into(),
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert!(!from.exists());
    assert!(to.exists());

    let strict = harness();
    let from2 = dir.path().join("c.txt");
    let to2 = dir.path().join("d.txt");
    std::fs::write(&from2, "x").unwrap();
    let outcome = strict
        .executor
        .execute(
            &c,
            &envelope(Action::MoveFile {
                from: from2.to_string_lossy().into(),
                to: to2.to_string_lossy().into(),
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(matches!(
        outcome.status,
        ExecutionStatus::ConfirmationRequired { .. }
    ));
    assert!(from2.exists());
}

#[tokio::test]
async fn permanent_delete_requires_confirmation_then_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trash.txt");
    std::fs::write(&path, "bye").unwrap();
    let h = harness();
    let c = AuthContext::session("ses_test")
        .with_working_directory(dir.path().to_string_lossy().to_string());
    let env = envelope(Action::DeleteFile {
        path: path.to_string_lossy().into(),
        permanent: true,
    });
    let first = h
        .executor
        .execute(&c, &env, ExecuteOptions::default())
        .await;
    let req = first.confirmation.expect("confirmation required");
    assert!(req.consequences.contains("cannot be undone"));
    assert!(matches!(
        req.risk,
        companion_protocol::RiskLevel::Destructive
    ));
    h.permissions
        .resolve_confirmation(&req.id, true, Some(GrantScope::Once), None)
        .unwrap();
    let second = h
        .executor
        .execute(&c, &env, ExecuteOptions::default())
        .await;
    assert!(second.ok, "status: {:?}", second.status);
    assert!(!path.exists());
}

#[tokio::test]
async fn focus_window_is_verified_against_current_foreground() {
    let h = harness();
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::FocusWindow { window_id: 200 }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert_eq!(h.backend.active_window().await.unwrap().unwrap().id, 200);
    let missing = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::FocusWindow { window_id: 9999 }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(!missing.ok);
    assert!(matches!(missing.status, ExecutionStatus::Failed { .. }));
}

#[tokio::test]
async fn semantic_invoke_and_set_value_go_through_accessibility_backend() {
    let h = harness();
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::InvokeElement {
                window_id: 100,
                runtime_id: "42,11".into(),
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert_eq!(h.backend.invoke_count("42,11"), 1);

    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::SetElementValue {
                window_id: 100,
                runtime_id: "42,12".into(),
                value: "new text".into(),
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    assert_eq!(h.backend.ax_value("42,12").as_deref(), Some("new text"));
}

#[tokio::test]
async fn ocr_screen_uses_configured_reader_or_reports_unsupported() {
    let h = harness();
    let action = Action::OcrScreen {
        monitor: None,
        window_id: None,
        region: None,
    };
    let without = h
        .executor
        .execute(&ctx(), &envelope(action.clone()), ExecuteOptions::default())
        .await;
    assert!(matches!(
        without.status,
        ExecutionStatus::Unsupported { .. }
    ));

    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_screen_reader(Arc::new(DummyReader));
    let with = executor
        .execute(&ctx(), &envelope(action), ExecuteOptions::default())
        .await;
    assert!(with.ok, "status: {:?}", with.status);
    assert_eq!(with.data["text"], "Hello from OCR");
}

#[tokio::test]
async fn cancelled_token_prevents_execution() {
    let h = harness();
    let token = CancellationToken::new();
    token.cancel();
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::ListWindows),
            ExecuteOptions {
                timeout_ms: 5_000,
                cancel: Some(token),
                pacing_ms: 0,
                ..Default::default()
            },
        )
        .await;
    assert!(!outcome.ok);
    assert!(matches!(outcome.status, ExecutionStatus::Cancelled { .. }));
}

#[tokio::test]
async fn opening_a_new_mock_window_can_be_focused() {
    let h = harness();
    let id = h.backend.add_window(MockWindow {
        id: 0,
        title: "Notes".into(),
        class_name: "Notes".into(),
        pid: 1,
        bounds: Rect::new(0, 0, 100, 100),
        minimized: false,
    });
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::OpenApplication {
                name: "notepad".into(),
                args: vec![],
            }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok);
    assert!(h.backend.opened_apps().iter().any(|a| a == "notepad"));
    let outcome = h
        .executor
        .execute(
            &ctx(),
            &envelope(Action::FocusWindow { window_id: id }),
            ExecuteOptions::default(),
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
}

#[tokio::test]
async fn agent_cursor_event_precedes_click_with_coordinates() {
    let h = harness();
    let frame = h
        .backend
        .capture_screen(&CaptureRequest::default())
        .await
        .unwrap();
    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_events(bus);
    let env = ActionEnvelope {
        action_id: new_id("act"),
        task_id: new_id("task"),
        generation: 0,
        issued_at_unix_ms: 0,
        action: Action::Click {
            x: 42,
            y: 24,
            button: companion_protocol::MouseButton::Left,
            count: 1,
        },
        observation: Some(ObservationToken {
            frame_hash: frame.content_hash.clone(),
            active_window_id: Some(100),
            captured_at_unix_ms: frame.captured_at_unix_ms,
        }),
        expected_window_id: Some(100),
    };
    let outcome = executor
        .execute(
            &ctx(),
            &env,
            ExecuteOptions {
                pacing_ms: 0,
                ..Default::default()
            },
        )
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut found = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ev)) => {
                if let CompanionEvent::AgentCursor {
                    active: true,
                    kind,
                    x,
                    y,
                    action_id,
                    ..
                } = ev.event
                {
                    assert_eq!(kind, "click");
                    assert_eq!(x, Some(42));
                    assert_eq!(y, Some(24));
                    assert_eq!(action_id.as_deref(), Some(env.action_id.as_str()));
                    found = true;
                    break;
                }
            }
            _ => continue,
        }
    }
    assert!(
        found,
        "executor must publish an AgentCursor event for the click"
    );
}

#[tokio::test]
async fn agent_cursor_follows_semantic_focus_and_window_targets() {
    let h = harness();
    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_events(bus);
    let invoke = envelope(Action::InvokeElement {
        window_id: 100,
        runtime_id: "42,11".into(),
    });
    let outcome = executor
        .execute(&ctx(), &invoke, ExecuteOptions::default())
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);

    let mut coords = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ev)) => {
                if let CompanionEvent::AgentCursor {
                    active: true,
                    kind,
                    x,
                    y,
                    action_id,
                    ..
                } = ev.event
                {
                    if action_id.as_deref() == Some(invoke.action_id.as_str()) {
                        assert_eq!(kind, "element");
                        coords = Some((x, y));
                        break;
                    }
                }
            }
            _ => continue,
        }
    }
    assert_eq!(
        coords,
        Some((Some(850), Some(124))),
        "semantic invoke must point at the element bounds centre"
    );

    let focus = envelope(Action::FocusElement {
        window_id: 100,
        runtime_id: "42,12".into(),
    });
    let outcome = executor
        .execute(&ctx(), &focus, ExecuteOptions::default())
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);
    let typed = envelope(Action::TypeText {
        text: "hola".into(),
    });
    let outcome = executor
        .execute(&ctx(), &typed, ExecuteOptions::default())
        .await;
    assert!(outcome.ok, "status: {:?}", outcome.status);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut typed_coords = None;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(ev)) => {
                if let CompanionEvent::AgentCursor {
                    active: true,
                    kind,
                    x,
                    y,
                    action_id,
                    ..
                } = ev.event
                {
                    if action_id.as_deref() == Some(typed.action_id.as_str()) {
                        assert_eq!(kind, "type");
                        typed_coords = Some((x, y));
                        break;
                    }
                }
            }
            _ => continue,
        }
    }
    assert_eq!(
        typed_coords,
        Some((Some(470), Some(350))),
        "typing must point at the focused element bounds centre"
    );
}

struct DummyVisualReader {
    change: Option<Arc<MockPlatform>>,
}

#[async_trait]
impl ScreenTextReader for DummyVisualReader {
    async fn read(&self, frame: &companion_protocol::ScreenFrame) -> Result<ScreenText, String> {
        DummyReader.read(frame).await
    }

    fn visual_locator_enabled(&self) -> bool {
        true
    }

    async fn locate_visual(
        &self,
        frame: &companion_protocol::ScreenFrame,
        _target: &str,
    ) -> Result<Rect, String> {
        if let Some(backend) = &self.change {
            backend.set_screen_seed(backend.screen_seed() + 1);
        }
        Ok(Rect::new(frame.origin_x + 10, frame.origin_y + 10, 1, 1))
    }
}

#[tokio::test]
async fn visual_locator_is_opt_in_and_highlights_without_input_or_planner_coordinates() {
    let h = harness();
    let action = Action::LocateVisual {
        target: "Save".into(),
    };
    let without = h
        .executor
        .execute(&ctx(), &envelope(action.clone()), ExecuteOptions::default())
        .await;
    assert!(matches!(
        without.status,
        ExecutionStatus::Unsupported { .. }
    ));
    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_events(bus)
    .with_screen_reader(Arc::new(DummyVisualReader { change: None }));
    let outcome = executor
        .execute(&ctx(), &envelope(action), ExecuteOptions::default())
        .await;
    assert!(outcome.ok, "{:?}", outcome.status);
    assert_eq!(outcome.data["highlighted"], true);
    assert!(outcome.data.get("x").is_none());
    assert!(outcome.data.get("y").is_none());
    assert!(h.backend.input_log().is_empty());
    let mut highlighted = false;
    while let Ok(event) = rx.try_recv() {
        if let CompanionEvent::ScreenAnnotation {
            annotation: Some(annotation),
            ..
        } = event.event
        {
            highlighted = annotation.shape == "circle";
        }
    }
    assert!(highlighted);
}

#[tokio::test]
async fn live_visual_locator_rejects_a_changed_target_patch() {
    let h = harness();
    let executor = Executor::new(
        h.backend.clone(),
        h.permissions.clone(),
        h.emergency.clone(),
    )
    .with_events(EventBus::new(64))
    .with_screen_reader(Arc::new(DummyVisualReader {
        change: Some(h.backend.clone()),
    }));
    let action = Action::LocateVisual {
        target: "Save".into(),
    };
    let outcome = executor
        .execute(&ctx(), &envelope(action), ExecuteOptions::default())
        .await;
    assert!(!outcome.ok);
    assert!(h.backend.input_log().is_empty());
    assert!(outcome.message.contains("changed"));
}
