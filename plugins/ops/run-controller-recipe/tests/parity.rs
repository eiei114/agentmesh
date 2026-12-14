use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_reference_fixtures_match() {
    let count = check_parity(&testdata(), agentmesh_ops_run_controller_recipe::handle)
        .expect("controller recipe cases should match Python output");
    assert!(count >= 4, "expected every recipe projection fixture");
}

#[test]
fn stdio_binary_matches_every_fixture() {
    let cases = load_parity_cases(&testdata()).expect("all parity fixtures must load");
    for case in cases {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-run-controller-recipe"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("stdio binary must start");
        serde_json::to_writer(child.stdin.as_mut().expect("stdin is piped"), &case.input)
            .expect("fixture must serialize");
        drop(child.stdin.take());
        let output = child.wait_with_output().expect("stdio binary must finish");
        assert!(output.status.success(), "case {}", case.name);
        assert!(output.stderr.is_empty(), "case {}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "case {}", case.name);
    }
}

#[test]
fn non_object_requests_are_rejected() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-run-controller-recipe"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
    child
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(b"[]")
        .expect("request must write");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("stdio binary must finish");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).expect("stdout must be JSON");
    assert_eq!(response["error"]["kind"], "invalid_request");
}
