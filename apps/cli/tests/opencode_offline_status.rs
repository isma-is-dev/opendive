use std::fs;
use std::net::TcpListener;
use std::process::Command;

use serde_json::Value;

#[test]
fn offline_status_distinguishes_blocked_configuration_from_stopped_local_service() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.json"),
        r#"{"settingsVersion":1,"execution":{"profile":"offline"},"providers":[]}"#,
    )
    .unwrap();
    let status = |endpoint: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_opendive"))
            .env("OPENCODE_SERVER_URL", endpoint)
            .env_remove("OPENCODE_PASSWORD")
            .env_remove("OPENCODE_SERVER_PASSWORD")
            .env("PATH", "")
            .arg("--home")
            .arg(dir.path())
            .args(["--mock", "--json", "opencode", "status"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    let blocked = status("file:///not-an-opencode-service");
    assert_eq!(blocked["available"], false);
    assert_eq!(blocked["blockedByOffline"], true);
    assert!(blocked["baseUrl"].is_null());
    assert!(blocked["detail"].as_str().unwrap().contains("this machine"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = listener.local_addr().unwrap();
    drop(listener);
    let stopped = status(&format!("http://{closed}"));
    assert_eq!(stopped["available"], false);
    assert_eq!(stopped["blockedByOffline"], false);
    assert!(stopped["detail"]
        .as_str()
        .unwrap()
        .contains("not reachable"));
}
