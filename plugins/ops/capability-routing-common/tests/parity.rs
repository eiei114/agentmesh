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
    assert_stdio_matches(
        include_bytes!("../testdata/rules-and-hints.input.json"),
        include_bytes!("../testdata/rules-and-hints.expected.json"),
    );
}

#[test]
fn stdio_matches_python_for_numeric_tokens() {
    assert_stdio_matches(
        include_bytes!("../testdata/explicit-numeric-tokens.input.json"),
        include_bytes!("../testdata/explicit-numeric-tokens.expected.json"),
    );
    assert_stdio_matches(
        include_bytes!("../testdata/explicit-numeric-token-tie.input.json"),
        include_bytes!("../testdata/explicit-numeric-token-tie.expected.json"),
    );
    assert_stdio_matches(
        include_bytes!("../testdata/rule-numeric-token.input.json"),
        include_bytes!("../testdata/rule-numeric-token.expected.json"),
    );
    assert_stdio_matches(
        include_bytes!("../testdata/rule-numeric-token-tie.input.json"),
        include_bytes!("../testdata/rule-numeric-token-tie.expected.json"),
    );
    assert_stdio_matches(
        include_bytes!("../testdata/explicit-numeric-token-adjacent.input.json"),
        include_bytes!("../testdata/explicit-numeric-token-adjacent.expected.json"),
    );
    assert_stdio_matches(
        include_bytes!("../testdata/rule-numeric-token-exact-tie.input.json"),
        include_bytes!("../testdata/rule-numeric-token-exact-tie.expected.json"),
    );
}

fn assert_stdio_matches(input: &[u8], expected: &[u8]) {
    let output = run_stdio(input);
    let expected: Value = serde_json::from_slice(expected).unwrap();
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
