use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_harvest_review_handoff::handle;
use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-harvest-review-handoff"))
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
fn stdio_rejects_missing_clock_and_invalid_request_shape() {
    for input in [
        "not JSON",
        r#"{"operation":"should_skip_handoff_check","issue":{}}"#,
        r#"{"operation":"should_skip_handoff_check","issue":{},"now":"bad"}"#,
        r#"{"operation":"should_skip_handoff_check","issue":{},"now":"2026-07-06T12:00:00Z","current_pr_head_sha":123}"#,
        r#"{"operation":"handoff_cooldown_hours","issue":[]}"#,
        r#"{"operation":"is_pr_bound_candidate","issue":{},"now":"2026-07-06T12:00:00Z"}"#,
        r#"{"operation":"metadata_handoff_is_current","issue":{},"current_sha":5}"#,
        r#"{"operation":"assess_handoff","issue":{}}"#,
        r#"{"operation":"assess_handoff","issue":{},"evidence":{"inspected":"yes"}}"#,
        r#"{"operation":"repair_fingerprint","issue_id":"a","pr_head_sha":1,"repair_reason":"r"}"#,
        r#"{"operation":"compact_primary_handoff","repair_candidates":["x"]}"#,
    ] {
        let out = stdio(input);
        assert_eq!(out.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request");
    }
}
