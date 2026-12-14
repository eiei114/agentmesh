use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_repair_daemon_liveness::handle;
use serde_json::{json, Value};

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::check_parity(&testdata, handle).expect("decisions should match Python");
}

fn run(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-repair-daemon-liveness"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdio_returns_probe_failure_as_data() {
    let output = run(include_str!("../testdata/daemon-failed-default.input.json"));
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"status": "unknown", "verified": false, "reason": "daemon_status_failed"})
    );
}

#[test]
fn stdio_rejects_invalid_requests() {
    for input in [
        "{",
        "[]",
        r#"{"operation":"start_daemon","exit_code":0,"stdout":"","stderr":""}"#,
        r#"{"operation":"daemon_status","exit_code":0.0,"stdout":"","stderr":""}"#,
        r#"{"operation":"daemon_status","exit_code":0,"stdout":""}"#,
        r#"{"operation":"local_runtime_online","exit_code":0,"stdout":[],"stderr":""}"#,
    ] {
        let output = run(input);
        assert_eq!(output.status.code(), Some(2), "{input}");
        let result = serde_json::from_slice::<Value>(&output.stdout).unwrap();
        assert_eq!(result["error"]["kind"], "invalid_request", "{input}");
    }
}
