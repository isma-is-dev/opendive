#![cfg(target_os = "linux")]

use std::fs;
use std::process::Command;

#[test]
fn headless_guide_reports_missing_capabilities_before_model_setup() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.json"),
        r#"{"settingsVersion":1,"execution":{"profile":"offline"},"providers":[]}"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_opendive"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_SESSION_TYPE")
        .env("PATH", "")
        .arg("--home")
        .arg(dir.path())
        .args(["guide", "show how to save a document"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("neither screen capture nor accessible window controls"),
        "{message}"
    );
}
