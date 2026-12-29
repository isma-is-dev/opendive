#![cfg(target_os = "linux")]

use std::fs;
use std::process::Command;

use serde_json::Value;

#[test]
fn distinguishes_empty_alsa_configuration_from_failed_probe() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("opendive");
    let empty = dir.path().join("empty-asound.conf");
    let missing = dir.path().join("missing-asound.conf");
    let malformed = dir.path().join("malformed-asound.conf");
    fs::write(&empty, "# No PCM devices in this test profile.\n").unwrap();

    fs::write(&malformed, "pcm.invalid {\n").unwrap();

    let run = |config: &std::path::Path, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_opendive"))
            .env("ALSA_CONFIG_PATH", config)
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env_remove("OPENCODE_SERVER_URL")
            .env_remove("OPENCODE_PASSWORD")
            .arg("--home")
            .arg(&data)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };

    for (config, expected) in [
        (&empty, "none_reported"),
        (&missing, "unavailable"),
        (&malformed, "unavailable"),
    ] {
        let stdout = run(config, &["--json", "voice", "--devices"]);
        let report: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(report["inputStatus"], expected, "config: {config:?}");
        assert_eq!(report["inputs"], serde_json::json!([]));
    }
    assert!(
        !data.exists(),
        "listing devices must not initialize a user profile"
    );
    let text = run(&missing, &["voice", "--devices"]);
    assert!(String::from_utf8_lossy(&text).contains("Could not check microphone inputs"));

    fs::create_dir(&data).unwrap();
    fs::write(
        data.join("config.json"),
        r#"{"settingsVersion":1,"execution":{"profile":"offline"},"providers":[]}"#,
    )
    .unwrap();

    for (config, expected) in [
        (&empty, "none_reported"),
        (&missing, "unavailable"),
        (&malformed, "unavailable"),
    ] {
        let stdout = run(config, &["--json", "--mock", "doctor"]);
        let report: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(report["profile"], "Offline");
        assert_eq!(report["voice"]["inputStatus"], expected);
        let check = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "voice.input")
            .unwrap();
        assert_eq!(check["ok"], expected == "none_reported");
    }
}
