use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_capability_routing_common::handle;
use agentmesh_ops_kit::{check_parity, EXIT_INVALID_REQUEST};
use serde_json::{json, Value};

#[test]
fn matches_python_fixtures() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    check_parity(&fixtures, handle).expect("all capability sets should match Python");
}

fn run_stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-capability-routing-common"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdio_returns_one_sorted_json_document() {
    let output = run_stdio(include_bytes!("../testdata/rules-and-hints.input.json"));
    let expected: Value =
        serde_json::from_slice(include_bytes!("../testdata/rules-and-hints.expected.json"))
            .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(output.stdout.ends_with(b"\n"));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        expected
    );
}

#[test]
fn stdio_rejects_an_invalid_request_shape() {
    let output = run_stdio(br#"{"issue":[],"registry":{}}"#);
    assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["kind"],
        json!("invalid_request")
    );
}
