use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_review_completion_native::handle;
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_python_fixtures() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-review-completion-native"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn binary_returns_one_result_per_request() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        let expected_exit = if case.expected.get("error").is_some() {
            1
        } else {
            0
        };
        assert_eq!(
            output.status.code(),
            Some(expected_exit),
            "{}: {output:?}",
            case.name
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            case.expected,
            "{}",
            case.name
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        if expected_exit == 0 {
            assert!(stderr.is_empty(), "{}: {stderr}", case.name);
        } else {
            assert_eq!(
                stderr.trim_end(),
                case.expected["error"]["message"].as_str().unwrap(),
                "{}",
                case.name
            );
        }
    }
}

#[test]
fn binary_rejects_invalid_wire_requests() {
    for input in [
        "not json",
        "[]",
        r#"{"bundle": {"schema_version": 1, "payload": {}, "payload_sha256": ""}}"#,
        r#"{"seal": "a"}"#,
        r#"{"seal": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "bundle": []}"#,
    ] {
        let output = stdio(input.as_bytes());
        assert_eq!(
            output.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {output:?}"
        );
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document["error"]["kind"],
            json!("invalid_request"),
            "{input}"
        );
        assert!(!output.stderr.is_empty(), "{input}");
    }
}

#[test]
fn a_rejected_bundle_writes_one_failed_result() {
    let output = stdio(br#"{"seal": "../foreign", "bundle": {}}"#);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"error": {"kind": "failed", "message": "completion_bundle_id_invalid"}})
    );
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim_end(),
        "completion_bundle_id_invalid"
    );
}
