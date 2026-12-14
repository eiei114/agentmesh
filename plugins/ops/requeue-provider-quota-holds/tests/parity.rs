use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_requeue_provider_quota_holds::handle;
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-requeue-provider-quota-holds"
    ))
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
fn stdio_returns_only_the_python_result_document() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let rejected =
            case.expected.pointer("/error/kind") == Some(&Value::String("failed".to_owned()));
        let out = stdio(&case.input.to_string());
        assert_eq!(
            out.status.code(),
            Some(i32::from(rejected)),
            "{}: {out:?}",
            case.name
        );
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if rejected {
            assert_eq!(
                stderr.trim_end(),
                case.expected["error"]["message"].as_str().unwrap()
            );
        } else {
            assert!(stderr.is_empty(), "{}: {out:?}", case.name);
        }
    }
}

#[test]
fn stdio_rejects_invalid_requests() {
    for input in [
        "not JSON",
        r#"{"operation":"unsupported"}"#,
        r#"{"operation":"stamp","run":[]}"#,
        r#"{"operation":"latest_failure","runs":{}}"#,
        r#"{"operation":"latest_failure","runs":[1]}"#,
        r#"{"operation":"requeue_reason","issue":{},"failed":{},"tasks":[],"now":"2026-12-01T04:00:00"}"#,
        r#"{"operation":"requeue_reason","issue":{"status":"blocked","metadata":"x"},"failed":{"id":"run-01","completed_at":"2026-12-01T03:00:00Z"},"tasks":[],"now":"2026-12-01T04:00:00Z"}"#,
        r#"{"operation":"requeue_reason","issue":{"status":"blocked","metadata":{"blocked_reason":"429"}},"failed":{"id":"run-01"},"tasks":[],"now":"2026-12-01T04:00:00Z"}"#,
        r#"{"operation":"metadata_steps","issue":{"metadata":{"blocked_reason":"429"}},"failed":{}}"#,
        r#"{"operation":"metadata_steps","issue":{"metadata":null},"failed":{"id":"run-01"}}"#,
        r#"{"operation":"metadata_command","ref":"issue-01","step":{}}"#,
        r#"{"operation":"metadata_command","ref":1,"step":{"delete":"blocked_reason"}}"#,
    ] {
        let out = stdio(input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
    }
}

#[test]
fn rejections_are_decisions_not_transport_errors() {
    let rejected = serde_json::json!({
        "operation": "latest_failure",
        "runs": [{"id": "run-01", "status": "failed", "completed_at": "2026-12-01T03:00:00Z",
                  "error": "disk full", "infra_failure": false}],
    });
    let out = stdio(&rejected.to_string());
    // The kit reports a `failed` result with exit 1; the document is the
    // decision, not an invalid request.
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["error"]["kind"], "failed");
    assert_eq!(value["error"]["message"], "latest_run_not_infra_failure");
}
