use std::path::{Path, PathBuf};
use std::sync::Arc;

use companion_protocol::{MessageRole, ModelRef};
use companion_storage::{ActionLogEntry, MemoryEntry, Storage, StorageError, StorageStats};
use serde_json::json;

struct TempDatabase {
    path: PathBuf,
}

impl TempDatabase {
    fn new(label: &str) -> Self {
        let file_name = format!(
            "companion-storage-{label}-{}-{}.sqlite",
            std::process::id(),
            companion_protocol::new_id("test")
        );
        Self {
            path: std::env::temp_dir().join(file_name),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut file = self.path.clone().into_os_string();
            file.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(file));
        }
    }
}

fn action_entry(id: &str, session_id: Option<&str>, created_at_unix_ms: u64) -> ActionLogEntry {
    ActionLogEntry {
        id: id.to_string(),
        session_id: session_id.map(str::to_owned),
        task_id: Some("task_1".to_string()),
        generation: Some(2),
        action_summary: "Open application 'Calculator'".to_string(),
        action_json: r#"{"type":"open_application","name":"Calculator"}"#.to_string(),
        category: "open_application".to_string(),
        risk: "low risk".to_string(),
        decision: "allowed".to_string(),
        result_ok: true,
        result_message: "opened".to_string(),
        duration_ms: 42,
        created_at_unix_ms,
    }
}

#[test]
fn create_session_defaults_and_get() {
    let storage = Storage::open_in_memory().unwrap();
    let created = storage.create_session("   ", None, false).unwrap();
    assert_eq!(created.title, "New chat");
    assert!(!created.pinned);
    assert!(!created.ephemeral);
    assert_eq!(created.message_count, 0);
    assert!(created.model.is_none());
    assert!(created.id.starts_with("ses_"));
    assert!(created.created_at_unix_ms > 0);
    assert_eq!(created.created_at_unix_ms, created.updated_at_unix_ms);

    let detail = storage
        .get_session(&created.id)
        .unwrap()
        .expect("session exists");
    assert_eq!(detail.summary, created);
    assert!(detail.messages.is_empty());
    assert!(storage.get_session("ses_missing").unwrap().is_none());
}

#[test]
fn session_model_ephemeral_and_updates() {
    let storage = Storage::open_in_memory().unwrap();
    let model = ModelRef::new("ollama", "llama3.2");
    let created = storage
        .create_session("  Model chat  ", Some(&model), true)
        .unwrap();
    assert_eq!(created.title, "Model chat");
    assert_eq!(created.model.as_ref(), Some(&model));
    assert!(created.ephemeral);

    let detail = storage.get_session(&created.id).unwrap().unwrap();
    assert_eq!(detail.summary.model.as_ref(), Some(&model));
    assert!(detail.summary.ephemeral);
    assert!(detail.summary.updated_at_unix_ms > 0);

    let other = ModelRef::new("openai", "gpt-4o-mini");
    assert!(storage
        .set_session_model(&created.id, Some(&other))
        .unwrap());
    let detail = storage.get_session(&created.id).unwrap().unwrap();
    assert_eq!(detail.summary.model.as_ref(), Some(&other));
    assert_eq!(
        detail.summary.updated_at_unix_ms,
        created.updated_at_unix_ms
    );

    assert!(storage.set_session_model(&created.id, None).unwrap());
    let detail = storage.get_session(&created.id).unwrap().unwrap();
    assert!(detail.summary.model.is_none());
    assert_eq!(
        detail.summary.updated_at_unix_ms,
        created.updated_at_unix_ms
    );
    assert!(!storage
        .set_session_model("ses_missing", Some(&other))
        .unwrap());
}

#[test]
fn rename_session_updates_title_and_timestamp() {
    let storage = Storage::open_in_memory().unwrap();
    let created = storage.create_session("Old title", None, false).unwrap();
    assert!(storage.rename_session(&created.id, "New title").unwrap());
    let detail = storage.get_session(&created.id).unwrap().unwrap();
    assert_eq!(detail.summary.title, "New title");
    assert_eq!(
        detail.summary.updated_at_unix_ms,
        created.updated_at_unix_ms
    );

    assert!(storage.rename_session(&created.id, "   ").unwrap());
    let detail = storage.get_session(&created.id).unwrap().unwrap();
    assert_eq!(detail.summary.title, "New chat");
    assert!(!storage.rename_session("ses_missing", "Nope").unwrap());
}

#[test]
fn pin_session_orders_pinned_first() {
    let storage = Storage::open_in_memory().unwrap();
    let a = storage.create_session("A", None, false).unwrap();
    let b = storage.create_session("B", None, false).unwrap();
    let c = storage.create_session("C", None, false).unwrap();

    let ids = |storage: &Storage| -> Vec<String> {
        storage
            .list_sessions(None, 50)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect()
    };
    assert_eq!(
        ids(&storage),
        vec![c.id.clone(), b.id.clone(), a.id.clone()]
    );

    assert!(storage.pin_session(&a.id, true).unwrap());
    let listed = storage.list_sessions(None, 50).unwrap();
    assert_eq!(listed[0].id, a.id);
    assert!(listed[0].pinned);
    assert_eq!(listed[1].id, c.id);
    assert_eq!(listed[2].id, b.id);
    assert!(storage.get_session(&a.id).unwrap().unwrap().summary.pinned);
    assert!(ids(&storage) == vec![a.id.clone(), c.id.clone(), b.id.clone()]);

    assert!(storage.pin_session(&a.id, false).unwrap());
    assert_eq!(
        ids(&storage),
        vec![c.id.clone(), b.id.clone(), a.id.clone()]
    );
    assert!(!storage.list_sessions(None, 50).unwrap()[0].pinned);
    assert!(!storage.pin_session("ses_missing", true).unwrap());
}

#[test]
fn messages_crud_and_ordering() {
    let storage = Storage::open_in_memory().unwrap();
    let session = storage.create_session("Chat", None, false).unwrap();
    let model = ModelRef::new("ollama", "qwen2.5");

    let m1 = storage
        .add_message(
            &session.id,
            MessageRole::System,
            "You are helpful",
            None,
            None,
        )
        .unwrap();
    let m2 = storage
        .add_message(
            &session.id,
            MessageRole::User,
            "Hello",
            Some(&model),
            Some("task_1"),
        )
        .unwrap();
    let m3 = storage
        .add_message(
            &session.id,
            MessageRole::Assistant,
            "Hi there",
            Some(&model),
            None,
        )
        .unwrap();
    let m4 = storage
        .add_message(
            &session.id,
            MessageRole::Tool,
            "result",
            None,
            Some("task_2"),
        )
        .unwrap();

    assert!(m1.id.starts_with("msg_"));
    assert_eq!(m2.model.as_ref(), Some(&model));
    assert_eq!(m2.task_id.as_deref(), Some("task_1"));
    assert!(m2.attachments.is_empty());
    assert!(m2.tool_calls.is_empty());
    assert!(m2.tool_call_id.is_none());
    assert!(m2.tool_name.is_none());
    assert!(m2.error.is_none());

    let listed = storage.list_messages(&session.id).unwrap();
    assert_eq!(
        listed.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
        vec![m1.id.clone(), m2.id.clone(), m3.id.clone(), m4.id.clone()]
    );
    assert_eq!(
        listed.iter().map(|m| m.role).collect::<Vec<_>>(),
        vec![
            MessageRole::System,
            MessageRole::User,
            MessageRole::Assistant,
            MessageRole::Tool
        ]
    );
    assert_eq!(listed[1].content, "Hello");
    assert_eq!(listed[1].model.as_ref(), Some(&model));
    assert_eq!(listed[3].task_id.as_deref(), Some("task_2"));

    storage
        .update_message_content(&m2.id, "Hello, edited")
        .unwrap();
    storage
        .update_message_content("msg_missing", "noop")
        .unwrap();
    let detail = storage.get_session(&session.id).unwrap().unwrap();
    assert_eq!(detail.summary.message_count, 4);
    assert_eq!(detail.messages[1].content, "Hello, edited");
    assert_eq!(detail.messages[1].role, MessageRole::User);
    assert_eq!(detail.messages[1].created_at_unix_ms, m2.created_at_unix_ms);

    assert!(storage.delete_message(&m3.id).unwrap());
    assert!(!storage.delete_message(&m3.id).unwrap());
    let detail = storage.get_session(&session.id).unwrap().unwrap();
    assert_eq!(detail.summary.message_count, 3);
    assert_eq!(
        detail
            .messages
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>(),
        vec![m1.id.clone(), m2.id.clone(), m4.id.clone()]
    );
    assert!(storage.list_messages("ses_missing").unwrap().is_empty());
}

#[test]
fn add_message_missing_session_rolls_back() {
    let storage = Storage::open_in_memory().unwrap();
    let session = storage.create_session("One", None, false).unwrap();
    let before = storage.stats().unwrap();

    let error = storage
        .add_message("ses_missing", MessageRole::User, "nope", None, None)
        .unwrap_err();
    assert!(matches!(error, StorageError::SessionNotFound(ref id) if id == "ses_missing"));
    assert_eq!(storage.stats().unwrap(), before);

    let after_ok = storage
        .add_message(&session.id, MessageRole::User, "yes", None, None)
        .unwrap();
    assert_eq!(after_ok.content, "yes");
    assert_eq!(storage.stats().unwrap().messages, 1);
}

#[test]
fn add_message_updates_session_timestamp_and_count() {
    let storage = Storage::open_in_memory().unwrap();
    let session = storage.create_session("Touch", None, false).unwrap();
    let message = storage
        .add_message(&session.id, MessageRole::User, "first", None, None)
        .unwrap();
    let detail = storage.get_session(&session.id).unwrap().unwrap();
    assert!(detail.summary.updated_at_unix_ms > session.updated_at_unix_ms);
    assert_eq!(
        detail.summary.updated_at_unix_ms,
        message.created_at_unix_ms
    );
    assert_eq!(detail.summary.message_count, 1);
    assert_eq!(detail.messages, vec![message]);
}

#[test]
fn search_sessions_by_title_and_content_case_insensitive() {
    let storage = Storage::open_in_memory().unwrap();
    let s_title = storage
        .create_session("Rust Migration Plan", None, false)
        .unwrap();
    let s_msg = storage.create_session("Dinner ideas", None, false).unwrap();
    storage
        .add_message(
            &s_msg.id,
            MessageRole::User,
            "Let's cook PASTA and talk about Rustacean tools",
            None,
            None,
        )
        .unwrap();
    let s_other = storage.create_session("Garden", None, false).unwrap();

    let ids = |query: Option<&str>, limit: u32| -> Vec<String> {
        storage
            .list_sessions(query, limit)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect()
    };

    assert_eq!(
        ids(Some("rust"), 50),
        vec![s_msg.id.clone(), s_title.id.clone()]
    );
    assert_eq!(ids(Some("MIGRATION"), 50), vec![s_title.id.clone()]);
    assert_eq!(ids(Some("pasta"), 50), vec![s_msg.id.clone()]);
    assert_eq!(ids(Some("GARDEN"), 50), vec![s_other.id.clone()]);
    assert!(ids(Some("does-not-exist"), 50).is_empty());

    let recent = vec![s_other.id.clone(), s_msg.id.clone(), s_title.id.clone()];
    assert_eq!(ids(None, 50), recent);
    assert_eq!(ids(Some(""), 50), recent);
    assert_eq!(ids(Some("   "), 50), recent);

    let found = storage.list_sessions(Some("pasta"), 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, s_msg.id);
    assert_eq!(found[0].message_count, 1);
    assert_eq!(found[0].title, "Dinner ideas");
}

#[test]
fn search_escapes_like_wildcards() {
    let storage = Storage::open_in_memory().unwrap();
    let s_percent = storage.create_session("100% done", None, false).unwrap();
    let s_under = storage.create_session("plan_a", None, false).unwrap();
    let s_plain = storage.create_session("plain plan", None, false).unwrap();
    let s_msg = storage.create_session("notes", None, false).unwrap();
    storage
        .add_message(
            &s_msg.id,
            MessageRole::User,
            "under_score and 100 percent",
            None,
            None,
        )
        .unwrap();

    let ids = |query: &str| -> Vec<String> {
        storage
            .list_sessions(Some(query), 100)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect()
    };

    // "%" must match only the literal percent sign, not act as a wildcard.
    assert_eq!(ids("%"), vec![s_percent.id.clone()]);
    assert_eq!(ids("100%"), vec![s_percent.id.clone()]);
    // "_" must match only literal underscores.
    let mut underscore_matches = ids("_");
    underscore_matches.sort();
    let mut expected_underscores = vec![s_under.id.clone(), s_msg.id.clone()];
    expected_underscores.sort();
    assert_eq!(underscore_matches, expected_underscores);
    assert_eq!(ids("plan_"), vec![s_under.id.clone()]);
    // Backslashes are escaped as well.
    assert!(ids("\\").is_empty());
    // Ordinary substrings still work, including inside message content.
    assert_eq!(ids("plain"), vec![s_plain.id.clone()]);
    assert_eq!(ids("percent"), vec![s_msg.id.clone()]);
}

#[test]
fn list_sessions_limit_is_clamped() {
    let storage = Storage::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for index in 0..3 {
        ids.push(
            storage
                .create_session(&format!("Session {index}"), None, false)
                .unwrap()
                .id,
        );
    }
    assert_eq!(storage.list_sessions(None, 0).unwrap().len(), 1);
    assert_eq!(storage.list_sessions(None, 0).unwrap()[0].id, ids[2]);
    assert_eq!(storage.list_sessions(None, 1).unwrap()[0].id, ids[2]);
    assert_eq!(storage.list_sessions(None, 2).unwrap().len(), 2);
    assert_eq!(storage.list_sessions(None, 50).unwrap().len(), 3);
    assert_eq!(storage.list_sessions(None, u32::MAX).unwrap().len(), 3);
}

#[test]
fn delete_session_cascades_messages() {
    let storage = Storage::open_in_memory().unwrap();
    let keep = storage.create_session("Keep", None, false).unwrap();
    let doomed = storage.create_session("Doomed", None, false).unwrap();
    storage
        .add_message(&doomed.id, MessageRole::User, "bye", None, None)
        .unwrap();
    storage
        .add_message(&doomed.id, MessageRole::Assistant, "bye bye", None, None)
        .unwrap();
    storage
        .add_message(&keep.id, MessageRole::User, "stay", None, None)
        .unwrap();

    let before = storage.stats().unwrap();
    assert_eq!((before.sessions, before.messages), (2, 3));

    assert!(storage.delete_session(&doomed.id).unwrap());
    assert!(!storage.delete_session(&doomed.id).unwrap());
    assert!(storage.get_session(&doomed.id).unwrap().is_none());
    assert!(storage.list_messages(&doomed.id).unwrap().is_empty());

    let after = storage.stats().unwrap();
    assert_eq!((after.sessions, after.messages), (1, 1));
    assert_eq!(storage.list_messages(&keep.id).unwrap().len(), 1);
}

#[test]
fn settings_roundtrip_upsert_delete() {
    let storage = Storage::open_in_memory().unwrap();
    assert!(storage.get_setting("missing").unwrap().is_none());
    assert!(storage.all_settings().unwrap().is_empty());

    let theme = json!({
        "mode": "dark",
        "accent": "#7c3aed",
        "nested": {"levels": [1, 2, 3], "enabled": true}
    });
    storage.set_setting("theme", &theme).unwrap();
    storage
        .set_setting("window", &json!({"width": 1280, "height": 720}))
        .unwrap();
    storage
        .set_setting("null_value", &serde_json::Value::Null)
        .unwrap();

    assert_eq!(storage.get_setting("theme").unwrap(), Some(theme.clone()));
    let all = storage.all_settings().unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(
        all.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["null_value", "theme", "window"]
    );
    assert_eq!(all.get("theme"), Some(&theme));
    assert_eq!(all.get("null_value"), Some(&serde_json::Value::Null));

    let updated = json!("light");
    storage.set_setting("theme", &updated).unwrap();
    assert_eq!(storage.get_setting("theme").unwrap(), Some(updated));
    assert_eq!(storage.stats().unwrap().settings, 3);

    assert!(storage.delete_setting("theme").unwrap());
    assert!(!storage.delete_setting("theme").unwrap());
    assert!(storage.get_setting("theme").unwrap().is_none());
    assert_eq!(storage.all_settings().unwrap().len(), 2);
}

#[test]
fn action_log_filters_and_clear() {
    let storage = Storage::open_in_memory().unwrap();
    let s1 = storage.create_session("One", None, false).unwrap();
    let s2 = storage.create_session("Two", None, false).unwrap();

    let first = action_entry("act_1", Some(&s1.id), 1_000);
    let mut second = action_entry("", None, 2_000);
    second.result_ok = false;
    second.result_message = "denied by user".to_string();
    second.decision = "denied".to_string();
    second.generation = None;
    second.task_id = None;
    let third = action_entry("act_3", Some(&s2.id), 3_000);

    storage.log_action(first.clone()).unwrap();
    storage.log_action(second).unwrap();
    storage.log_action(third.clone()).unwrap();

    let all = storage.list_actions(None, 10).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0], third);
    assert_eq!(all[2], first);
    assert_eq!(all[1].created_at_unix_ms, 2_000);
    assert!(all[1].id.starts_with("act_"));
    assert!(all[1].id.len() > 4);
    assert!(!all[1].result_ok);
    assert_eq!(all[1].decision, "denied");
    assert_eq!(all[1].result_message, "denied by user");
    assert_eq!(all[1].generation, None);
    assert_eq!(all[1].task_id, None);

    let for_s1 = storage.list_actions(Some(&s1.id), 10).unwrap();
    assert_eq!(for_s1, vec![first.clone()]);
    let for_s2 = storage.list_actions(Some(&s2.id), 10).unwrap();
    assert_eq!(for_s2, vec![third.clone()]);
    assert!(storage
        .list_actions(Some("ses_none"), 10)
        .unwrap()
        .is_empty());

    let limited = storage.list_actions(None, 2).unwrap();
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[0], third);
    assert_eq!(limited[1].created_at_unix_ms, 2_000);

    // Equal timestamps fall back to insertion order, newest first.
    storage
        .log_action(action_entry("act_tie_a", Some(&s1.id), 5_000))
        .unwrap();
    storage
        .log_action(action_entry("act_tie_b", Some(&s1.id), 5_000))
        .unwrap();
    let top = storage.list_actions(Some(&s1.id), 3).unwrap();
    assert_eq!(top[0].id, "act_tie_b");
    assert_eq!(top[1].id, "act_tie_a");
    assert_eq!(top[2].id, "act_1");

    let cleared = storage.clear_actions().unwrap();
    assert_eq!(cleared, 5);
    assert!(storage.list_actions(None, 10).unwrap().is_empty());
    assert_eq!(storage.clear_actions().unwrap(), 0);
}

#[test]
fn memories_crud_toggle_and_delete() {
    let storage = Storage::open_in_memory().unwrap();
    let first = storage
        .add_memory("Prefers dark mode", Some("preference"))
        .unwrap();
    let second = storage.add_memory("Lives in Asturias", None).unwrap();

    assert_eq!(first.content, "Prefers dark mode");
    assert_eq!(first.category.as_deref(), Some("preference"));
    assert!(first.enabled);
    assert!(first.id.starts_with("mem_"));
    assert!(first.created_at_unix_ms > 0);
    assert!(second.category.is_none());
    assert!(second.created_at_unix_ms > first.created_at_unix_ms);

    let listed = storage.list_memories().unwrap();
    assert_eq!(listed, vec![second.clone(), first.clone()]);

    assert!(storage.set_memory_enabled(&first.id, false).unwrap());
    let listed = storage.list_memories().unwrap();
    assert!(!listed.iter().find(|m| m.id == first.id).unwrap().enabled);
    assert!(listed.iter().find(|m| m.id == second.id).unwrap().enabled);

    assert!(storage.set_memory_enabled(&first.id, true).unwrap());
    assert!(
        storage
            .list_memories()
            .unwrap()
            .iter()
            .find(|m| m.id == first.id)
            .unwrap()
            .enabled
    );
    assert!(!storage.set_memory_enabled("mem_missing", false).unwrap());
    assert!(!storage.delete_memory("mem_missing").unwrap());

    assert!(storage.delete_memory(&second.id).unwrap());
    assert!(!storage.delete_memory(&second.id).unwrap());
    assert_eq!(storage.list_memories().unwrap(), vec![first]);
}

#[test]
fn export_all_contains_all_data() {
    let storage = Storage::open_in_memory().unwrap();
    let model = ModelRef::new("ollama", "llama3");
    let s1 = storage
        .create_session("Export me", Some(&model), false)
        .unwrap();
    storage
        .add_message(&s1.id, MessageRole::User, "Hello export", None, None)
        .unwrap();
    let msg2 = storage
        .add_message(
            &s1.id,
            MessageRole::Assistant,
            "Exported reply",
            Some(&model),
            Some("task_export"),
        )
        .unwrap();
    let s2 = storage.create_session("Empty session", None, true).unwrap();
    storage.pin_session(&s2.id, true).unwrap();
    storage
        .set_setting("theme", &json!({"mode": "dark"}))
        .unwrap();
    storage
        .set_setting("onboarding", &json!({"complete": true}))
        .unwrap();
    let mut act = action_entry("act_export", Some(&s1.id), 4_242);
    act.risk = "read-only".to_string();
    storage.log_action(act).unwrap();
    let mem = storage.add_memory("Remember this", Some("fact")).unwrap();

    let export = storage.export_all().unwrap();
    let object = export.as_object().unwrap();
    assert_eq!(object.len(), 5);
    for key in [
        "exportedAtUnixMs",
        "sessions",
        "settings",
        "actions",
        "memories",
    ] {
        assert!(object.contains_key(key), "missing export key {key}");
    }
    assert!(export["exportedAtUnixMs"].as_u64().unwrap() > 0);

    let sessions = export["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["summary"]["id"], json!(s2.id.as_str()));
    assert_eq!(sessions[0]["summary"]["pinned"], json!(true));
    assert_eq!(sessions[0]["summary"]["ephemeral"], json!(true));
    assert_eq!(sessions[0]["messages"], json!([]));

    assert_eq!(sessions[1]["summary"]["id"], json!(s1.id.as_str()));
    assert_eq!(sessions[1]["summary"]["title"], json!("Export me"));
    assert_eq!(sessions[1]["summary"]["ephemeral"], json!(false));
    assert_eq!(sessions[1]["summary"]["model"], json!("ollama/llama3"));
    assert_eq!(sessions[1]["summary"]["messageCount"], json!(2));
    assert_eq!(
        sessions[1]["summary"]["createdAtUnixMs"],
        json!(s1.created_at_unix_ms)
    );

    let messages = sessions[1]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], json!("Hello export"));
    assert_eq!(messages[0]["role"], json!("user"));
    assert_eq!(messages[1]["id"], json!(msg2.id.as_str()));
    assert_eq!(messages[1]["role"], json!("assistant"));
    assert_eq!(messages[1]["taskId"], json!("task_export"));
    assert_eq!(messages[1]["model"], json!("ollama/llama3"));
    assert_eq!(
        messages[1]["createdAtUnixMs"],
        json!(msg2.created_at_unix_ms)
    );

    assert_eq!(
        export["settings"],
        json!({"onboarding": {"complete": true}, "theme": {"mode": "dark"}})
    );

    let actions = export["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["id"], json!("act_export"));
    assert_eq!(actions[0]["sessionId"], json!(s1.id.as_str()));
    assert_eq!(actions[0]["taskId"], json!("task_1"));
    assert_eq!(actions[0]["generation"], json!(2));
    assert_eq!(actions[0]["risk"], json!("read-only"));
    assert_eq!(actions[0]["decision"], json!("allowed"));
    assert_eq!(actions[0]["resultOk"], json!(true));
    assert_eq!(actions[0]["resultMessage"], json!("opened"));
    assert_eq!(actions[0]["durationMs"], json!(42));
    assert_eq!(actions[0]["createdAtUnixMs"], json!(4_242));

    let memories = export["memories"].as_array().unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0], json!(mem));
}

#[test]
fn delete_all_clears_tables_and_stats() {
    let storage = Storage::open_in_memory().unwrap();
    assert_eq!(storage.stats().unwrap(), StorageStats::default());

    let s = storage.create_session("Stats", None, false).unwrap();
    storage
        .add_message(&s.id, MessageRole::User, "one", None, None)
        .unwrap();
    storage
        .add_message(&s.id, MessageRole::Assistant, "two", None, None)
        .unwrap();
    let s2 = storage.create_session("Second", None, false).unwrap();
    storage
        .add_message(&s2.id, MessageRole::User, "three", None, None)
        .unwrap();
    storage.set_setting("a", &json!(1)).unwrap();
    storage.set_setting("b", &json!(2)).unwrap();
    storage.set_setting("c", &json!([3])).unwrap();
    storage
        .log_action(action_entry("act_a", Some(&s.id), 10))
        .unwrap();
    storage.log_action(action_entry("act_b", None, 20)).unwrap();
    storage.add_memory("mem one", None).unwrap();
    storage.add_memory("mem two", Some("fact")).unwrap();
    storage.add_memory("mem three", None).unwrap();

    let stats = storage.stats().unwrap();
    assert_eq!(
        stats,
        StorageStats {
            sessions: 2,
            messages: 3,
            actions: 2,
            memories: 3,
            settings: 3
        }
    );

    storage.delete_all().unwrap();
    assert_eq!(storage.stats().unwrap(), StorageStats::default());
    assert!(storage.list_sessions(None, 50).unwrap().is_empty());
    assert!(storage.list_actions(None, 50).unwrap().is_empty());
    assert!(storage.list_memories().unwrap().is_empty());
    assert!(storage.all_settings().unwrap().is_empty());
    assert!(storage.get_setting("a").unwrap().is_none());
    assert!(storage.get_session(&s.id).unwrap().is_none());
    assert!(storage.list_messages(&s.id).unwrap().is_empty());

    // The store remains usable after a full reset.
    let fresh = storage.create_session("Fresh", None, false).unwrap();
    storage
        .add_message(&fresh.id, MessageRole::User, "works", None, None)
        .unwrap();
    let stats = storage.stats().unwrap();
    assert_eq!((stats.sessions, stats.messages), (1, 1));
}

#[test]
fn file_persistence_across_reopen() {
    let db = TempDatabase::new("persistence");
    let model = ModelRef::new("ollama", "mistral");
    let session_id;
    let message_id;
    let memory_id;
    {
        let storage = Storage::open(db.path()).unwrap();
        let session = storage
            .create_session("Persisted", Some(&model), false)
            .unwrap();
        session_id = session.id.clone();
        let message = storage
            .add_message(
                &session.id,
                MessageRole::User,
                "Hello disk",
                Some(&model),
                Some("task_disk"),
            )
            .unwrap();
        message_id = message.id.clone();
        storage
            .set_setting("theme", &json!({"mode": "dark"}))
            .unwrap();
        storage
            .log_action(action_entry("act_persist", Some(&session.id), 1_234))
            .unwrap();
        let memory = storage.add_memory("persist me", Some("fact")).unwrap();
        memory_id = memory.id.clone();
    }
    assert!(db.path().exists());

    {
        let reopened = Storage::open(db.path()).unwrap();
        let detail = reopened.get_session(&session_id).unwrap().unwrap();
        assert_eq!(detail.summary.title, "Persisted");
        assert_eq!(detail.summary.model.as_ref(), Some(&model));
        assert_eq!(detail.summary.message_count, 1);
        assert_eq!(detail.messages.len(), 1);
        assert_eq!(detail.messages[0].id, message_id);
        assert_eq!(detail.messages[0].content, "Hello disk");
        assert_eq!(detail.messages[0].task_id.as_deref(), Some("task_disk"));
        assert_eq!(detail.messages[0].model.as_ref(), Some(&model));
        assert_eq!(
            reopened.get_setting("theme").unwrap(),
            Some(json!({"mode": "dark"}))
        );
        let actions = reopened.list_actions(None, 10).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].id, "act_persist");
        assert_eq!(actions[0].session_id.as_deref(), Some(session_id.as_str()));
        let memories = reopened.list_memories().unwrap();
        assert_eq!(memories.len(), 1);
        assert_eq!(memories[0].id, memory_id);
        assert_eq!(memories[0].content, "persist me");
        assert_eq!(
            reopened.stats().unwrap(),
            StorageStats {
                sessions: 1,
                messages: 1,
                actions: 1,
                memories: 1,
                settings: 1
            }
        );
    }

    // Reopening an already-migrated database is idempotent.
    {
        let again = Storage::open(db.path()).unwrap();
        assert_eq!(again.stats().unwrap().sessions, 1);
    }
}

#[test]
fn open_creates_directories_and_configures_wal() {
    let root = std::env::temp_dir().join(format!(
        "companion-storage-dir-{}-{}",
        std::process::id(),
        companion_protocol::new_id("test")
    ));
    let path = root.join("nested").join("deeper").join("companion.sqlite");
    {
        let storage = Storage::open(&path).unwrap();
        storage.create_session("Nested", None, false).unwrap();
    }
    assert!(path.exists());

    let conn = rusqlite::Connection::open(&path).unwrap();
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    let user_version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert_eq!(user_version, 1);
    drop(conn);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn timestamps_are_strictly_increasing() {
    let storage = Storage::open_in_memory().unwrap();
    let first = storage.create_session("First", None, false).unwrap();
    let second = storage.create_session("Second", None, false).unwrap();
    assert!(second.created_at_unix_ms > first.created_at_unix_ms);
    assert!(second.updated_at_unix_ms > first.updated_at_unix_ms);

    let session = storage.create_session("Order", None, false).unwrap();
    let m1 = storage
        .add_message(&session.id, MessageRole::User, "one", None, None)
        .unwrap();
    let m2 = storage
        .add_message(&session.id, MessageRole::Assistant, "two", None, None)
        .unwrap();
    let m3 = storage
        .add_message(&session.id, MessageRole::User, "three", None, None)
        .unwrap();
    assert!(m1.created_at_unix_ms < m2.created_at_unix_ms);
    assert!(m2.created_at_unix_ms < m3.created_at_unix_ms);

    let detail = storage.get_session(&session.id).unwrap().unwrap();
    assert!(detail.summary.updated_at_unix_ms >= m3.created_at_unix_ms);
    assert_eq!(
        detail.summary.created_at_unix_ms,
        session.created_at_unix_ms
    );
    let contents: Vec<&str> = detail.messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(contents, vec!["one", "two", "three"]);

    let memories: Vec<MemoryEntry> = (0..3)
        .map(|index| {
            storage
                .add_memory(&format!("memory {index}"), None)
                .unwrap()
        })
        .collect();
    assert!(memories[0].created_at_unix_ms < memories[1].created_at_unix_ms);
    assert!(memories[1].created_at_unix_ms < memories[2].created_at_unix_ms);
    assert_eq!(
        storage.list_memories().unwrap(),
        vec![
            memories[2].clone(),
            memories[1].clone(),
            memories[0].clone()
        ]
    );
}

#[test]
fn concurrent_access_through_arc() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Storage>();

    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let worker_count = 4usize;
    let messages_per_worker = 5usize;
    let mut handles = Vec::new();
    for worker in 0..worker_count {
        let storage = Arc::clone(&storage);
        handles.push(std::thread::spawn(move || {
            let session = storage
                .create_session(&format!("Worker {worker}"), None, false)
                .unwrap();
            for index in 0..messages_per_worker {
                let role = if index % 2 == 0 {
                    MessageRole::User
                } else {
                    MessageRole::Assistant
                };
                let content = format!("worker {worker} message {index}");
                let message = storage
                    .add_message(&session.id, role, &content, None, None)
                    .unwrap();
                assert_eq!(message.content, content);
            }
            storage
                .set_setting(&format!("worker_{worker}"), &json!(worker))
                .unwrap();
            let mut entry = action_entry(
                &format!("act_worker_{worker}"),
                Some(&session.id),
                1_000 + worker as u64,
            );
            entry.task_id = Some(format!("task_worker_{worker}"));
            storage.log_action(entry).unwrap();
            storage
                .add_memory(&format!("worker {worker} memory"), Some("worker"))
                .unwrap();
            session.id
        }));
    }
    let session_ids: Vec<String> = handles
        .into_iter()
        .map(|handle| handle.join().expect("worker thread must not panic"))
        .collect();

    let stats = storage.stats().unwrap();
    assert_eq!(stats.sessions, worker_count as u64);
    assert_eq!(stats.messages, (worker_count * messages_per_worker) as u64);
    assert_eq!(stats.actions, worker_count as u64);
    assert_eq!(stats.memories, worker_count as u64);
    assert_eq!(stats.settings, worker_count as u64);

    for (worker, session_id) in session_ids.iter().enumerate() {
        let detail = storage.get_session(session_id).unwrap().unwrap();
        assert_eq!(detail.summary.title, format!("Worker {worker}"));
        assert_eq!(detail.messages.len(), messages_per_worker);
        let contents: Vec<String> = detail.messages.iter().map(|m| m.content.clone()).collect();
        let expected: Vec<String> = (0..messages_per_worker)
            .map(|index| format!("worker {worker} message {index}"))
            .collect();
        assert_eq!(contents, expected);
        assert_eq!(
            storage.get_setting(&format!("worker_{worker}")).unwrap(),
            Some(json!(worker))
        );
        let actions = storage.list_actions(Some(session_id), 10).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].id, format!("act_worker_{worker}"));
    }
}

#[test]
fn public_types_serialize_as_camel_case() {
    let memory = MemoryEntry {
        id: "mem_1".to_string(),
        content: "Remember".to_string(),
        category: Some("fact".to_string()),
        created_at_unix_ms: 42,
        enabled: true,
    };
    let memory_json = serde_json::to_value(&memory).unwrap();
    assert_eq!(
        memory_json,
        json!({
            "id": "mem_1",
            "content": "Remember",
            "category": "fact",
            "createdAtUnixMs": 42,
            "enabled": true
        })
    );
    assert_eq!(
        serde_json::from_value::<MemoryEntry>(memory_json).unwrap(),
        memory
    );

    let entry = action_entry("act_1", Some("ses_1"), 99);
    let entry_json = serde_json::to_value(&entry).unwrap();
    let object = entry_json.as_object().unwrap();
    for key in [
        "id",
        "sessionId",
        "taskId",
        "generation",
        "actionSummary",
        "actionJson",
        "category",
        "risk",
        "decision",
        "resultOk",
        "resultMessage",
        "durationMs",
        "createdAtUnixMs",
    ] {
        assert!(object.contains_key(key), "missing key {key}");
    }
    assert!(!object.contains_key("session_id"));
    assert_eq!(
        serde_json::from_value::<ActionLogEntry>(entry_json).unwrap(),
        entry
    );

    let stats_json = serde_json::to_value(StorageStats {
        sessions: 1,
        messages: 2,
        actions: 3,
        memories: 4,
        settings: 5,
    })
    .unwrap();
    assert_eq!(
        stats_json,
        json!({"sessions": 1, "messages": 2, "actions": 3, "memories": 4, "settings": 5})
    );
}

#[test]
fn missing_session_operations_are_safe() {
    let storage = Storage::open_in_memory().unwrap();
    assert!(storage.get_session("ses_missing").unwrap().is_none());
    assert!(!storage.rename_session("ses_missing", "x").unwrap());
    assert!(!storage.set_session_model("ses_missing", None).unwrap());
    assert!(!storage.pin_session("ses_missing", true).unwrap());
    assert!(!storage.delete_session("ses_missing").unwrap());
    assert!(storage.list_messages("ses_missing").unwrap().is_empty());
    assert!(storage
        .list_sessions(Some("anything"), 50)
        .unwrap()
        .is_empty());

    let error = storage
        .add_message("ses_missing", MessageRole::User, "hello", None, None)
        .unwrap_err();
    match error {
        StorageError::SessionNotFound(id) => assert_eq!(id, "ses_missing"),
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(storage.stats().unwrap(), StorageStats::default());
}
