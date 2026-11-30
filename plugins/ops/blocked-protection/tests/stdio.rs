use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

fn run(request: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-blocked-protection"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn emits_one_reason_or_null() {
    for (input, expected) in [
        (
            include_bytes!("../testdata/flag-precedence.input.json").as_slice(),
            json!("protected:production_allowed"),
        ),
        (
            include_bytes!("../testdata/dependency-blocked.input.json").as_slice(),
            Value::Null,
        ),
    ] {
        let output = run(input);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            expected
        );
    }
}

#[test]
fn rejects_non_object_requests() {
    let output = run(b"[]");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["kind"], "invalid_request");
}
