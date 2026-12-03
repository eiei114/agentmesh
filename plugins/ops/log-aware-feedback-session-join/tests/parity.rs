use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_log_aware_feedback_session_join::handle;
use serde_json::json;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 21, "expected coverage for every ported helper");
}

#[test]
fn fixtures_cover_every_op() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for op in [
        "join_sessions_with_feedback",
        "event_join_keys",
        "event_session_paths",
        "unique_strings",
        "compact_joined_record",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_cover_listed_boundary_cases() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for name in [
        "join-direct-session-and-orphans",
        "join-missing-session-file-warns",
        "join-fallback-context-without-session-file",
        "join-uses-issue-key-from-session-workdir",
        "join-two-events-share-one-issue-key",
        "join-second-event-with-same-raw-issue-key-unmatched",
        "join-missing-session-file-then-workdir",
        "join-duplicate-same-scope-key",
        "join-compacts-away-zero-tokens-and-empty-warnings",
        "join-top-n-truncation-uncapped-orphans",
        "join-missing-session-file-run-id-context",
        "join-normalized-path-match",
        "join-empty-inputs",
        "event-join-keys-dedupes-and-trims",
        "event-session-paths-normalizes",
        "event-session-paths-absent",
        "unique-strings-order",
        "compact-joined-record-fallbacks",
        "compact-joined-record-unpriced-cost",
        "compact-joined-record-unknown-cost-status",
    ] {
        assert!(
            cases.iter().any(|case| case.name == name),
            "no fixture {name}"
        );
    }
}

#[test]
fn stdio_binary_matches_every_python_fixture() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for case in cases {
        let mut child = Command::new(env!(
            "CARGO_BIN_EXE_agentmesh-ops-log-aware-feedback-session-join"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
        serde_json::to_writer(child.stdin.as_mut().expect("stdin is piped"), &case.input)
            .expect("fixture must serialize");
        drop(child.stdin.take());
        let output = child.wait_with_output().expect("stdio binary must finish");
        let expect_error = case.expected.pointer("/error/kind").is_some();
        assert_eq!(
            output.status.code(),
            Some(if expect_error { 2 } else { 0 }),
            "case {}",
            case.name
        );
        let actual: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "case {}", case.name);
    }
}

#[test]
fn orphan_session_count_is_not_capped_by_top_n() {
    let sessions: Vec<serde_json::Value> = (0..4)
        .map(|index| {
            json!({
                "session_id": format!("orphan-{index}"),
                "session_file": format!("sessions/orphan-{index}.jsonl"),
                "total_tokens": 1000 + index
            })
        })
        .collect();
    let document = handle(json!({
        "op": "join_sessions_with_feedback",
        "session_records": sessions,
        "events": [],
        "top_n": 1
    }))
    .expect("valid request");
    assert_eq!(
        document["orphan_sessions"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(document["orphan_session_count"], json!(4));
    assert_eq!(document["joined_count"], json!(0));
}

#[test]
fn join_never_reads_files_or_paths() {
    // A home-shaped path is only normalized and echoed; the crate must not
    // resolve, stat or open anything.
    let document = handle(json!({
        "op": "join_sessions_with_feedback",
        "session_records": [],
        "events": [{
            "controller": "todo-runner",
            "session_file": "~/.multica/pi-sessions/Session.JSONL"
        }],
        "top_n": 5
    }))
    .expect("valid request");
    assert_eq!(
        document["missing_session_warnings"],
        json!(["missing_session_file:~/.multica/pi-sessions/session.jsonl"])
    );
    // No join key is present, so Python leaves this event unmatched.
    assert_eq!(document["joined_count"], json!(0));
    assert_eq!(document["orphan_sessions"], json!([]));
}

#[test]
fn invalid_requests_are_rejected() {
    assert!(handle(json!([])).is_err());
    assert!(handle(json!({"op": "nope"})).is_err());
    assert!(handle(json!({"op": "event_join_keys"})).is_err());
    assert!(handle(json!({"op": "event_join_keys", "event": []})).is_err());
    assert!(handle(json!({"op": "unique_strings", "values": "not-a-list"})).is_err());
    assert!(handle(json!({"op": "unique_strings", "values": [[]]})).is_err());
    assert!(handle(json!({"op": "join_sessions_with_feedback", "events": []})).is_err());
    assert!(handle(json!({
        "op": "join_sessions_with_feedback",
        "session_records": [],
        "events": [],
        "top_n": "5"
    }))
    .is_err());
    assert!(handle(json!({
        "op": "join_sessions_with_feedback",
        "session_records": [],
        "events": [{"selected_issue_keys": "DOT-1"}]
    }))
    .is_err());
    assert!(handle(json!({
        "op": "compact_joined_record",
        "event": {"controller": "x"},
        "session": {"warnings": "w1"},
        "join_method": "issue_key_context"
    }))
    .is_err());
    assert!(handle(json!({"op": "compact_joined_record", "event": {}})).is_err());
}
