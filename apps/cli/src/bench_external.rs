//! Minimal external benchmark harness for OSWorld / WindowsAgentArena task
//! files.
//!
//! It lowers the OSWorld `computer_13` JSON action space (also accepted by
//! WindowsAgentArena's OSWorld-derived desktop environment when configured
//! with `action_space="computer_13"`) into OpenDive's typed `Action` values
//! and runs scripted `agent_actions` traces through the `Executor` with the
//! deterministic `MockPlatform`, so permission and freshness gates are
//! exercised exactly as in the real gateway.
//!
//! It does **not** run the OSWorld/WAA VM controller, task `config` commands,
//! `evaluator` code or raw PyAutoGUI strings. Tasks without a scripted action
//! trace are reported as `blocked` (they need a VM and a live agent/planner).
//! This is a protocol adapter / smoke harness, not an official benchmark run.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use companion_computer::testing::MockPlatform;
use companion_computer::{requires_fresh_context, ExecuteOptions, Executor};
use companion_platform::PlatformBackend;
use companion_protocol::{
    new_id, now_unix_ms, Action, ActionEnvelope, CaptureRequest, MouseButton, ObservationToken,
};
use companion_security::{AuthContext, EmergencyStop, PermissionEngine, PolicyConfig};
use serde_json::{json, Value};

const DEFAULT_TASKS_JSON: &str = include_str!("../../../benchmarks/external/smoke-tasks.json");
const SESSION_ID: &str = "ses_external_bench";
const MAX_COORD: f64 = 100_000.0;

#[derive(Debug, Clone)]
struct ExternalTask {
    id: String,
    instruction: String,
    actions: Option<Vec<Value>>,
    expected: Expected,
}

#[derive(Debug, Clone, Default)]
struct Expected {
    min_input_events: Option<usize>,
    input_contains: Vec<String>,
    final_control: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum BridgeStep {
    Action(Action),
    Wait,
    Done,
    Fail,
}

#[derive(Debug, Clone, PartialEq)]
struct Lowered {
    source: String,
    step: BridgeStep,
}

#[derive(Debug, Clone)]
struct StepResult {
    index: usize,
    source: String,
    mapped: String,
    ok: bool,
    status: String,
    message: String,
    duration_ms: u64,
}

#[derive(Debug, Clone)]
struct TaskResult {
    id: String,
    instruction: String,
    status: String,
    duration_ms: u64,
    control: Option<String>,
    steps: Vec<StepResult>,
    input_log: Vec<String>,
    details: String,
}

fn parse_tasks(input: &str) -> Result<Vec<ExternalTask>, String> {
    let root: Value = serde_json::from_str(input).map_err(|e| format!("invalid task JSON: {e}"))?;
    let items: Vec<&Value> = match &root {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) => {
            if let Some(Value::Array(items)) = map.get("tasks") {
                items.iter().collect()
            } else if map.contains_key("instruction") {
                vec![&root]
            } else {
                return Err(
                    "task JSON must be an array, a single task object, or {\"tasks\": [...]}"
                        .into(),
                );
            }
        }
        _ => return Err("task JSON must be an array or object".into()),
    };
    if items.is_empty() {
        return Err("task JSON contains no tasks".into());
    }
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| parse_task(item).map_err(|e| format!("task #{index}: {e}")))
        .collect()
}

fn parse_task(item: &Value) -> Result<ExternalTask, String> {
    let obj = item.as_object().ok_or("task must be an object")?;
    let id = obj
        .get("id")
        .or_else(|| obj.get("task_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("task is missing a non-empty string id")?;
    let instruction = obj
        .get("instruction")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("task is missing a non-empty instruction")?;
    let actions = match obj.get("agent_actions") {
        None | Some(Value::Null) => None,
        Some(Value::Array(steps)) => Some(steps.clone()),
        Some(_) => return Err(format!("task '{id}': agent_actions must be an array")),
    };
    let expected = match obj.get("expected") {
        None | Some(Value::Null) => Expected::default(),
        Some(Value::Object(exp)) => {
            let min_input_events = match exp.get("min_input_events") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .ok_or("expected.min_input_events must be a non-negative integer")?
                        as usize,
                ),
            };
            let input_contains = match exp.get("input_contains") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(list)) => {
                    list.iter()
                        .map(|value| {
                            value.as_str().map(str::to_string).ok_or_else(|| {
                                "expected.input_contains must be strings".to_string()
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?
                }
                Some(_) => return Err("expected.input_contains must be an array".into()),
            };
            let final_control = match exp.get("final_control") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .ok_or("expected.final_control must be DONE or FAIL")?
                        .trim()
                        .to_ascii_uppercase(),
                ),
            };
            Expected {
                min_input_events,
                input_contains,
                final_control,
            }
        }
        Some(_) => return Err("expected must be an object".into()),
    };
    Ok(ExternalTask {
        id: id.to_string(),
        instruction: instruction.to_string(),
        actions,
        expected,
    })
}

fn field<'a>(raw: &'a Value, params: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    params
        .and_then(|p| p.get(name))
        .or_else(|| raw.get(name))
        .filter(|value| !value.is_null())
}

fn number_as_f64(value: &Value, label: &str) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{label} must be a finite number"))
}

fn coord(value: &Value, label: &str) -> Result<i32, String> {
    let n = number_as_f64(value, label)?;
    if !(0.0..=MAX_COORD).contains(&n) {
        return Err(format!("{label} {n} is outside 0..={MAX_COORD}"));
    }
    Ok(n.round() as i32)
}

fn signed_int(value: &Value, label: &str) -> Result<i32, String> {
    let n = number_as_f64(value, label)?.round();
    let limit = f64::from(i32::MAX);
    if !(-limit..=limit).contains(&n) {
        return Err(format!("{label} {n} is out of range"));
    }
    Ok(n as i32)
}

fn parse_button(value: Option<&Value>) -> Result<MouseButton, String> {
    let Some(value) = value else {
        return Ok(MouseButton::Left);
    };
    let button = value.as_str().ok_or("button must be a string")?;
    match button.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!("unsupported mouse button '{other}'")),
    }
}

fn click_point(
    raw: &Value,
    params: Option<&Value>,
    pointer: &mut Option<(i32, i32)>,
    action: &str,
) -> Result<(i32, i32), String> {
    let x = field(raw, params, "x");
    let y = field(raw, params, "y");
    let point = match (x, y) {
        (Some(x), Some(y)) => (coord(x, "x")?, coord(y, "y")?),
        (None, None) => pointer
            .ok_or_else(|| format!("{action} without x/y requires a previous pointer position"))?,
        _ => {
            return Err(format!(
                "{action} requires both x and y when either is given"
            ))
        }
    };
    *pointer = Some(point);
    Ok(point)
}

fn raw_source(raw: &Value) -> String {
    raw.get("action_type")
        .or_else(|| raw.get("type"))
        .or_else(|| raw.get("action"))
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string()
}

fn lower_action(raw: &Value, pointer: &mut Option<(i32, i32)>) -> Result<Lowered, String> {
    let obj = raw.as_object().ok_or("action must be a JSON object")?;
    let kind = obj
        .get("action_type")
        .or_else(|| obj.get("type"))
        .or_else(|| obj.get("action"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("action is missing action_type")?;
    let source = kind.to_ascii_uppercase().replace(['-', ' '], "_");
    let params = match obj.get("parameters") {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => obj.get("parameters"),
        Some(_) => return Err("parameters must be an object".into()),
    };
    let step = match source.as_str() {
        "MOVE_TO" => {
            let x = coord(field(raw, params, "x").ok_or("MOVE_TO requires x")?, "x")?;
            let y = coord(field(raw, params, "y").ok_or("MOVE_TO requires y")?, "y")?;
            *pointer = Some((x, y));
            BridgeStep::Action(Action::MovePointer { x, y })
        }
        "CLICK" => {
            let (x, y) = click_point(raw, params, pointer, "CLICK")?;
            let button = parse_button(field(raw, params, "button"))?;
            let count =
                match field(raw, params, "num_clicks").or_else(|| field(raw, params, "clicks")) {
                    None => 1,
                    Some(value) => {
                        let n = number_as_f64(value, "num_clicks")?.round();
                        if !(1.0..=3.0).contains(&n) {
                            return Err(format!("num_clicks {n} must be between 1 and 3"));
                        }
                        n as u32
                    }
                };
            BridgeStep::Action(Action::Click {
                x,
                y,
                button,
                count,
            })
        }
        "RIGHT_CLICK" => {
            let (x, y) = click_point(raw, params, pointer, "RIGHT_CLICK")?;
            BridgeStep::Action(Action::Click {
                x,
                y,
                button: MouseButton::Right,
                count: 1,
            })
        }
        "DOUBLE_CLICK" => {
            let (x, y) = click_point(raw, params, pointer, "DOUBLE_CLICK")?;
            BridgeStep::Action(Action::Click {
                x,
                y,
                button: MouseButton::Left,
                count: 2,
            })
        }
        "DRAG_TO" => {
            let (from_x, from_y) = pointer.ok_or(
                "DRAG_TO requires a current pointer position from a previous MOVE_TO/CLICK",
            )?;
            let to_x = coord(field(raw, params, "x").ok_or("DRAG_TO requires x")?, "x")?;
            let to_y = coord(field(raw, params, "y").ok_or("DRAG_TO requires y")?, "y")?;
            *pointer = Some((to_x, to_y));
            BridgeStep::Action(Action::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            })
        }
        "SCROLL" => {
            let dx = signed_int(field(raw, params, "dx").ok_or("SCROLL requires dx")?, "dx")?;
            let dy = signed_int(field(raw, params, "dy").ok_or("SCROLL requires dy")?, "dy")?;
            let (x, y) = match *pointer {
                Some((x, y)) => (Some(x), Some(y)),
                None => (None, None),
            };
            BridgeStep::Action(Action::Scroll {
                x,
                y,
                delta_x: dx,
                delta_y: dy,
            })
        }
        "TYPING" => {
            let text = field(raw, params, "text")
                .and_then(Value::as_str)
                .ok_or("TYPING requires a string text")?
                .to_string();
            BridgeStep::Action(Action::TypeText { text })
        }
        "PRESS" => {
            let key = field(raw, params, "key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("PRESS requires a non-empty key")?
                .to_string();
            BridgeStep::Action(Action::PressKeys { keys: vec![key] })
        }
        "HOTKEY" => {
            let keys =
                match field(raw, params, "keys") {
                    Some(Value::Array(items)) => items
                        .iter()
                        .map(|value| {
                            value
                                .as_str()
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "HOTKEY keys must be non-empty strings".to_string())
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    Some(Value::String(joined)) => {
                        joined.split_whitespace().map(str::to_string).collect()
                    }
                    _ => return Err(
                        "HOTKEY requires keys (array of strings or whitespace-separated string)"
                            .into(),
                    ),
                };
            if keys.is_empty() {
                return Err("HOTKEY requires at least one key".into());
            }
            BridgeStep::Action(Action::PressKeys { keys })
        }
        "WAIT" => BridgeStep::Wait,
        "DONE" => BridgeStep::Done,
        "FAIL" => BridgeStep::Fail,
        "MOUSE_DOWN" | "MOUSE_UP" | "KEY_DOWN" | "KEY_UP" => {
            return Err(format!(
                "{source} is not representable as one atomic OpenDive Action (press/release primitives are unsupported; use CLICK, HOTKEY or PRESS)"
            ));
        }
        other => return Err(format!("unsupported action_type '{other}'")),
    };
    Ok(Lowered { source, step })
}

async fn observe(
    backend: &Arc<MockPlatform>,
) -> Result<(Option<ObservationToken>, Option<u64>), String> {
    let frame = backend
        .capture_screen(&CaptureRequest::default())
        .await
        .map_err(|e| format!("capture failed: {e}"))?;
    let active = backend
        .active_window()
        .await
        .map_err(|e| format!("active_window failed: {e}"))?;
    let active_id = active.map(|w| w.id);
    Ok((
        Some(ObservationToken {
            frame_hash: frame.content_hash.clone(),
            active_window_id: active_id,
            captured_at_unix_ms: now_unix_ms(),
        }),
        active_id,
    ))
}

async fn execute_task(task: &ExternalTask) -> TaskResult {
    let started = Instant::now();
    let Some(actions) = &task.actions else {
        return TaskResult {
            id: task.id.clone(),
            instruction: task.instruction.clone(),
            status: "blocked".into(),
            duration_ms: started.elapsed().as_millis() as u64,
            control: None,
            steps: Vec::new(),
            input_log: Vec::new(),
            details: "no agent_actions trace in the task file: official OSWorld/WAA tasks need the VM desktop controller and a live agent/planner; task config commands and evaluator code are never executed by this harness".into(),
        };
    };
    let backend = Arc::new(MockPlatform::new());
    let executor = Executor::new(
        backend.clone() as Arc<dyn PlatformBackend>,
        Arc::new(PermissionEngine::new(PolicyConfig::default())),
        EmergencyStop::new(),
    );
    let mut pointer: Option<(i32, i32)> = None;
    let mut steps: Vec<StepResult> = Vec::new();
    let mut control: Option<String> = None;
    let mut failure: Option<String> = None;

    for (index, raw) in actions.iter().enumerate() {
        let lowered = match lower_action(raw, &mut pointer) {
            Ok(lowered) => lowered,
            Err(err) => {
                steps.push(StepResult {
                    index,
                    source: raw_source(raw),
                    mapped: "unmapped".into(),
                    ok: false,
                    status: "unmapped".into(),
                    message: err.clone(),
                    duration_ms: 0,
                });
                control = Some("ERROR".into());
                failure = Some(format!("step {index} could not be lowered: {err}"));
                break;
            }
        };
        match lowered.step {
            BridgeStep::Wait => steps.push(StepResult {
                index,
                source: lowered.source,
                mapped: "wait".into(),
                ok: true,
                status: "control".into(),
                message: "WAIT is a benchmark control step (no desktop action)".into(),
                duration_ms: 0,
            }),
            BridgeStep::Done | BridgeStep::Fail => {
                let ctrl = if lowered.step == BridgeStep::Done {
                    "DONE"
                } else {
                    "FAIL"
                };
                steps.push(StepResult {
                    index,
                    source: lowered.source,
                    mapped: "control".into(),
                    ok: true,
                    status: "control".into(),
                    message: format!("{ctrl} benchmark control step"),
                    duration_ms: 0,
                });
                control = Some(ctrl.into());
                break;
            }
            BridgeStep::Action(action) => {
                let action_started = Instant::now();
                let observed = if requires_fresh_context(&action) {
                    observe(&backend).await
                } else {
                    Ok((None, None))
                };
                let (observation, expected_window_id) = match observed {
                    Ok(pair) => pair,
                    Err(err) => {
                        steps.push(StepResult {
                            index,
                            source: lowered.source,
                            mapped: action.category().as_str().into(),
                            ok: false,
                            status: "observation_failed".into(),
                            message: err.clone(),
                            duration_ms: action_started.elapsed().as_millis() as u64,
                        });
                        control = Some("ERROR".into());
                        failure = Some(format!("step {index} observation failed: {err}"));
                        break;
                    }
                };
                let mapped = action.category().as_str().to_string();
                let envelope = ActionEnvelope {
                    action_id: new_id("act"),
                    task_id: format!("task_{}", task.id),
                    generation: 0,
                    issued_at_unix_ms: now_unix_ms(),
                    action,
                    observation,
                    expected_window_id,
                };
                let outcome = executor
                    .execute(
                        &AuthContext::session(SESSION_ID),
                        &envelope,
                        ExecuteOptions::default(),
                    )
                    .await;
                let ok = outcome.ok;
                steps.push(StepResult {
                    index,
                    source: lowered.source,
                    mapped,
                    ok,
                    status: outcome.status.label().into(),
                    message: outcome.message.clone(),
                    duration_ms: action_started.elapsed().as_millis() as u64,
                });
                if !ok {
                    control = Some("ERROR".into());
                    failure = Some(format!(
                        "step {index} failed: {} ({})",
                        outcome.status.label(),
                        outcome.message
                    ));
                    break;
                }
            }
        }
    }

    let input_log = backend.input_log();
    let expected_control = task
        .expected
        .final_control
        .clone()
        .unwrap_or_else(|| "DONE".into());
    let mut issues: Vec<String> = Vec::new();
    if let Some(err) = failure {
        issues.push(err);
    } else if control.as_deref() != Some(expected_control.as_str()) {
        issues.push(format!(
            "expected final control {expected_control}, got {}",
            control.as_deref().unwrap_or("end of trace")
        ));
    }
    if let Some(min) = task.expected.min_input_events {
        if input_log.len() < min {
            issues.push(format!(
                "expected at least {min} mock input events, got {}",
                input_log.len()
            ));
        }
    }
    for needle in &task.expected.input_contains {
        if !input_log.iter().any(|line| line.contains(needle)) {
            issues.push(format!("input log missing '{needle}'"));
        }
    }
    let status = if issues.is_empty() { "pass" } else { "fail" };
    let details = if issues.is_empty() {
        format!(
            "{} step(s) lowered and run through Executor; control={}; input_events={}",
            steps.len(),
            control.as_deref().unwrap_or("-"),
            input_log.len()
        )
    } else {
        issues.join("; ")
    };
    TaskResult {
        id: task.id.clone(),
        instruction: task.instruction.clone(),
        status: status.into(),
        duration_ms: started.elapsed().as_millis() as u64,
        control,
        steps,
        input_log,
        details,
    }
}

fn truncate(text: &str, max: usize) -> String {
    text.chars()
        .take(max)
        .collect::<String>()
        .replace('\n', " ")
}

pub async fn run(json_output: bool, suite: &str, tasks_path: Option<&Path>) -> Result<(), String> {
    let suite_norm = suite
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_', ' '], "");
    let suite_label = match suite_norm.as_str() {
        "osworld" => "osworld",
        "windowsagentarena" | "waa" => "windowsagentarena",
        other => {
            return Err(format!(
                "unsupported external suite '{other}'; expected osworld or windowsagentarena"
            ))
        }
    };
    let (input, source_label) = match tasks_path {
        Some(path) => (
            fs::read_to_string(path)
                .map_err(|e| format!("cannot read tasks file {}: {e}", path.display()))?,
            format!("file: {}", path.display()),
        ),
        None => (
            DEFAULT_TASKS_JSON.to_string(),
            "built-in benchmarks/external/smoke-tasks.json".to_string(),
        ),
    };
    let tasks = parse_tasks(&input)?;
    let mut results = Vec::with_capacity(tasks.len());
    for task in &tasks {
        results.push(execute_task(task).await);
    }
    let pass_count = results.iter().filter(|r| r.status == "pass").count();
    let fail_count = results.iter().filter(|r| r.status == "fail").count();
    let blocked_count = results.iter().filter(|r| r.status == "blocked").count();

    if json_output {
        let report = json!({
            "tool": "opendive bench external",
            "version": env!("CARGO_PKG_VERSION"),
            "timestampUnixMs": now_unix_ms(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "suite": suite_label,
            "backend": "mock (in-memory deterministic platform; no real desktop/VM actions)",
            "adapter": "OSWorld computer_13 JSON actions -> OpenDive typed Action -> Executor (fresh observation per input step, PermissionEngine default policy)",
            "tasksSource": source_label,
            "limitations": [
                "Protocol adapter and smoke harness only; not an official OSWorld or WindowsAgentArena score.",
                "Task config commands, evaluator code and raw PyAutoGUI strings are never executed.",
                "Tasks without scripted agent_actions are reported as blocked (need the VM controller and a live agent/planner).",
                "MOUSE_DOWN/MOUSE_UP/KEY_DOWN/KEY_UP are not representable as one atomic OpenDive Action and are rejected."
            ],
            "tasks": results.iter().map(|r| json!({
                "id": r.id,
                "instruction": r.instruction,
                "status": r.status,
                "durationMs": r.duration_ms,
                "control": r.control,
                "steps": r.steps.iter().map(|s| json!({
                    "index": s.index,
                    "source": s.source,
                    "mapped": s.mapped,
                    "ok": s.ok,
                    "status": s.status,
                    "message": s.message,
                    "durationMs": s.duration_ms,
                })).collect::<Vec<_>>(),
                "inputLog": r.input_log,
                "details": r.details,
            })).collect::<Vec<_>>(),
            "summary": {
                "pass": pass_count,
                "fail": fail_count,
                "blocked": blocked_count,
                "total": results.len(),
            }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
        if fail_count > 0 {
            return Err(format!("{fail_count} external benchmark task(s) failed"));
        }
        return Ok(());
    }

    println!(
        "opendive bench external — OpenDive {}, {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!(
        "suite: {suite_label} | tasks: {source_label} | backend: mock (OSWorld computer_13 actions -> Executor)"
    );
    println!();
    println!(
        "{:<36} {:<8} {:>6} {:>5} details",
        "id", "status", "ms", "steps"
    );
    for r in &results {
        println!(
            "{:<36} {:<8} {:>6} {:>5} {}",
            truncate(&r.id, 36),
            r.status,
            r.duration_ms,
            r.steps.len(),
            truncate(&r.details, 130)
        );
    }
    println!();
    println!(
        "summary: {} pass, {} fail, {} blocked ({})",
        pass_count,
        fail_count,
        blocked_count,
        results.len()
    );
    println!("note: protocol smoke on the mock backend; not an official OSWorld/WindowsAgentArena score.");
    println!("Raw report: opendive bench external --json");
    if fail_count > 0 {
        return Err(format!("{fail_count} external benchmark task(s) failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fixture_includes_smoke_and_blocked_tasks() {
        let tasks = parse_tasks(DEFAULT_TASKS_JSON).expect("fixture parses");
        assert_eq!(tasks.len(), 3);
        assert!(tasks[0].actions.as_ref().is_some_and(|a| a.len() == 11));
        assert_eq!(tasks[0].expected.min_input_events, Some(9));
        assert!(tasks[2].actions.is_none());
    }

    #[test]
    fn parse_accepts_single_and_wrapped_task_shapes() {
        let single = r#"{"id":"one","instruction":"do it"}"#;
        assert_eq!(parse_tasks(single).unwrap()[0].id, "one");
        let wrapped = r#"{"tasks":[{"task_id":"two","instruction":"do it"}]}"#;
        assert_eq!(parse_tasks(wrapped).unwrap()[0].id, "two");
        assert!(parse_tasks("[]").is_err());
        assert!(parse_tasks(r#"{"id":"x"}"#).is_err());
        assert!(parse_tasks(r#"[{"id":"x","instruction":"y","agent_actions":"nope"}]"#).is_err());
    }

    #[test]
    fn lowers_computer_13_actions_to_typed_actions() {
        let mut pointer = None;
        let lowered = lower_action(
            &json!({"action_type": "MOVE_TO", "parameters": {"x": 10.4, "y": 20.6}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::MovePointer { x: 10, y: 21 })
        );
        assert_eq!(pointer, Some((10, 21)));

        let lowered = lower_action(
            &json!({"action_type": "CLICK", "parameters": {"x": 10, "y": 21, "button": "right", "num_clicks": 3}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Click {
                x: 10,
                y: 21,
                button: MouseButton::Right,
                count: 3
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "TYPING", "parameters": {"text": "hello"}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::TypeText {
                text: "hello".into()
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "PRESS", "parameters": {"key": "enter"}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::PressKeys {
                keys: vec!["enter".into()]
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "HOTKEY", "parameters": {"keys": ["ctrl", "s"]}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::PressKeys {
                keys: vec!["ctrl".into(), "s".into()]
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "HOTKEY", "parameters": {"keys": "ctrl shift esc"}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::PressKeys {
                keys: vec!["ctrl".into(), "shift".into(), "esc".into()]
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "SCROLL", "parameters": {"dx": 0, "dy": -3}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Scroll {
                x: Some(10),
                y: Some(21),
                delta_x: 0,
                delta_y: -3
            })
        );

        let lowered = lower_action(
            &json!({"action_type": "DRAG_TO", "parameters": {"x": 50, "y": 60}}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Drag {
                from_x: 10,
                from_y: 21,
                to_x: 50,
                to_y: 60
            })
        );
        assert_eq!(pointer, Some((50, 60)));

        assert_eq!(
            lower_action(&json!({"action_type": "WAIT"}), &mut pointer)
                .unwrap()
                .step,
            BridgeStep::Wait
        );
        assert_eq!(
            lower_action(&json!({"action_type": "DONE"}), &mut pointer)
                .unwrap()
                .step,
            BridgeStep::Done
        );
        assert_eq!(
            lower_action(&json!({"action_type": "FAIL"}), &mut pointer)
                .unwrap()
                .step,
            BridgeStep::Fail
        );
    }

    #[test]
    fn lowers_lowercase_flattened_actions_and_current_pointer() {
        let mut pointer = None;
        let lowered = lower_action(
            &json!({"type": "move_to", "x": 640, "y": 360}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::MovePointer { x: 640, y: 360 })
        );
        let lowered = lower_action(&json!({"type": "click"}), &mut pointer).unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Click {
                x: 640,
                y: 360,
                button: MouseButton::Left,
                count: 1
            })
        );
        let lowered = lower_action(&json!({"type": "double-click"}), &mut pointer).unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Click {
                x: 640,
                y: 360,
                button: MouseButton::Left,
                count: 2
            })
        );
        let lowered = lower_action(
            &json!({"type": "right click", "x": 1, "y": 2}),
            &mut pointer,
        )
        .unwrap();
        assert_eq!(
            lowered.step,
            BridgeStep::Action(Action::Click {
                x: 1,
                y: 2,
                button: MouseButton::Right,
                count: 1
            })
        );
    }

    #[test]
    fn rejects_unsupported_or_malformed_actions() {
        let mut pointer = None;
        for kind in ["MOUSE_DOWN", "MOUSE_UP", "KEY_DOWN", "KEY_UP"] {
            let err = lower_action(&json!({"action_type": kind}), &mut pointer).unwrap_err();
            assert!(err.contains("not representable"), "{kind}: {err}");
        }
        assert!(
            lower_action(&json!({"action_type": "TELEPORT"}), &mut pointer)
                .unwrap_err()
                .contains("unsupported action_type")
        );
        assert!(lower_action(&json!({"action_type": "CLICK"}), &mut pointer)
            .unwrap_err()
            .contains("previous pointer position"));
        assert!(lower_action(
            &json!({"action_type": "DRAG_TO", "parameters": {"x": 1, "y": 2}}),
            &mut pointer
        )
        .unwrap_err()
        .contains("previous MOVE_TO/CLICK"));
        assert!(lower_action(
            &json!({"action_type": "MOVE_TO", "parameters": {"x": -1, "y": 2}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "MOVE_TO", "parameters": {"x": 1, "y": 2.5e6}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "MOVE_TO", "parameters": {"x": "1", "y": 2}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "CLICK", "parameters": {"x": 1}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "CLICK", "parameters": {"x": 1, "y": 2, "button": "side"}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "CLICK", "parameters": {"x": 1, "y": 2, "num_clicks": 5}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "HOTKEY", "parameters": {"keys": []}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "HOTKEY", "parameters": {"keys": ["ctrl", ""]}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "PRESS", "parameters": {"key": "  "}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "SCROLL", "parameters": {"dx": 0}}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(
            &json!({"action_type": "WAIT", "parameters": []}),
            &mut pointer
        )
        .is_err());
        assert!(lower_action(&json!("CLICK"), &mut pointer).is_err());
    }

    #[tokio::test]
    async fn smoke_tasks_pass_through_executor_and_blocked_task_is_reported() {
        let tasks = parse_tasks(DEFAULT_TASKS_JSON).unwrap();
        let mut results = Vec::new();
        for task in &tasks {
            results.push(execute_task(task).await);
        }
        let pass = results.iter().filter(|r| r.status == "pass").count();
        let fail = results.iter().filter(|r| r.status == "fail").count();
        let blocked = results.iter().filter(|r| r.status == "blocked").count();
        assert_eq!((pass, fail, blocked), (2, 0, 1), "{results:#?}");
        let first = &results[0];
        assert_eq!(first.control.as_deref(), Some("DONE"));
        for expected in [
            "move_pointer 320,240",
            "click Left x1 at 320,240",
            "type hello from OpenDive",
            "keys enter",
            "keys ctrl+s",
            "click Left x2 at 200,180",
            "click Right x1 at 200,180",
            "scroll 0,-3",
            "drag 200,180->420,300",
        ] {
            assert!(
                first.input_log.iter().any(|line| line == expected),
                "missing {expected}: {:?}",
                first.input_log
            );
        }
        assert_eq!(first.input_log.len(), 9);
        let second = &results[1];
        assert!(second
            .input_log
            .contains(&"click Left x1 at 640,360".into()));
    }

    #[tokio::test]
    async fn failing_expected_checks_and_unmapped_steps_fail_the_task() {
        let task = ExternalTask {
            id: "expect-fail".into(),
            instruction: "smoke".into(),
            actions: Some(vec![json!({"action_type": "DONE"})]),
            expected: Expected {
                min_input_events: Some(1),
                input_contains: vec!["never".into()],
                final_control: None,
            },
        };
        let result = execute_task(&task).await;
        assert_eq!(result.status, "fail");
        assert!(result.details.contains("at least 1 mock input events"));
        assert!(result.details.contains("missing 'never'"));

        let unmapped = ExternalTask {
            id: "unmapped".into(),
            instruction: "smoke".into(),
            actions: Some(vec![
                json!({"action_type": "KEY_DOWN", "parameters": {"key": "a"}}),
            ]),
            expected: Expected::default(),
        };
        let result = execute_task(&unmapped).await;
        assert_eq!(result.status, "fail");
        assert_eq!(result.control.as_deref(), Some("ERROR"));
        assert_eq!(result.steps[0].status, "unmapped");
    }
}
