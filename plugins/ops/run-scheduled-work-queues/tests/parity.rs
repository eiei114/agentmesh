use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_run_scheduled_work_queues::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_reference_fixtures_match() {
    let count = check_parity(&testdata(), handle).expect("coalescing cases should match Python");
    assert!(count >= 24, "expected every coalescing fixture");
}

#[test]
fn stdio_binary_matches_every_fixture() {
    for case in load_parity_cases(&testdata()).expect("all parity fixtures must load") {
        let mut child = Command::new(env!(
            "CARGO_BIN_EXE_agentmesh-ops-run-scheduled-work-queues"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
        child
            .stdin
            .as_mut()
            .expect("stdin is piped")
            .write_all(case.input.to_string().as_bytes())
            .expect("request must write");
        drop(child.stdin.take());
        let output = child.wait_with_output().expect("stdio binary must finish");
        let expected_code = if case.expected.get("error").is_some() {
            i32::from(EXIT_INVALID_REQUEST)
        } else {
            0
        };
        assert_eq!(output.status.code(), Some(expected_code), "{}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn non_json_requests_are_rejected() {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-run-scheduled-work-queues"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("stdio binary must start");
    child
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(b"not json")
        .expect("request must write");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("stdio binary must finish");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).expect("stdout must be JSON");
    assert_eq!(response["error"]["kind"], "invalid_request");
}

#[test]
fn previous_state_must_be_text_or_null() {
    let request = serde_json::json!({ "previous_state": 12, "now": "2026-11-05T07:00:00+00:00" });
    let error = handle(request).expect_err("number is not a state text");
    assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
}
