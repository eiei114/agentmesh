use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_review_drain_common::handle;
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-review-drain-common"))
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
        let out = stdio(&case.input.to_string());
        assert!(out.status.success(), "{}: {:?}", case.name, out);
        assert!(out.stderr.is_empty(), "{}: {:?}", case.name, out);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_invalid_requests() {
    for input in [
        "not JSON",
        r#"{"operation":"unsupported"}"#,
        r#"{"operation":"evaluate","count":40,"state":{},"now":"2026-11-07T01:00:00"}"#,
        r#"{"operation":"evaluate","count":40,"state":{},"now":"bad"}"#,
        r#"{"operation":"evaluate","count":40,"policy":[],"state":{},"now":"2026-11-07T01:00:00Z"}"#,
        r#"{"operation":"evaluate","count":40,"policy":{},"state":[],"now":"2026-11-07T01:00:00Z"}"#,
        r#"{"operation":"evaluate","count":40,"policy":{"enabled":true,"enter_at":"forty","exit_at":30},"state":{},"now":"2026-11-07T01:00:00Z"}"#,
        r#"{"operation":"evaluate","count":40,"policy":{"enabled":true,"enter_at":40,"stall_alert_hours":"many"},"state":{"active":true},"now":"2026-11-07T01:00:00Z"}"#,
        r#"{"operation":"resolve_policy","policy":[]}"#,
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
