use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{io::Write, str};

use agentmesh_ops_free_implementation_lanes::handle;
use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn run(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-free-implementation-lanes"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("start stdio binary");
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().expect("wait for stdio binary")
}

#[test]
fn projection_matches_python() {
    assert_eq!(check_parity(&testdata(), handle).unwrap(), 18);
}

#[test]
fn stdio_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = run(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert_eq!(str::from_utf8(&output.stdout).unwrap().lines().count(), 1);
        assert!(output.stdout.ends_with(b"\n"));
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_bad_json_and_shapes() {
    for input in ["not JSON", "{}", r#"{"policy":null,"inventory":null}"#] {
        let output = run(input.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{input}");
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual["error"]["kind"], "invalid_request", "{input}");
    }
    // A wrong exhaustion shape is a data problem, not a request shape problem:
    // Python's `active_exhausted` membership test would need a mapping, so the
    // fleet is disabled instead of the request being rejected.
    let output =
        run(br#"{"policy":null,"inventory":null,"exhausted_models":{"opencode/x-free":1.0}}"#);
    assert_eq!(output.status.code(), Some(0));
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(actual["available"], Value::Bool(false));
}
