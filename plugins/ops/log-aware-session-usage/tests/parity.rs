use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_log_aware_session_usage::handle;
use serde_json::json;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 55, "expected coverage for all ported helpers");
}

#[test]
fn fixtures_cover_every_op() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for op in [
        "extract_session_usage",
        "session_id_from_path",
        "parse_session_timestamp",
        "issue_key_from_workdir",
        "issue_workdir_pattern",
        "tool_loop_patterns",
        "session_in_window",
        "known_cost_usd",
        "summarize_costs",
        "format_cost_usd",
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
        "extract-session-normal-and-malformed",
        "extract-session-missing-usage",
        "extract-session-metadata-from-issue-workdir",
        "extract-session-file-missing",
        "extract-session-stat-failed",
        "extract-session-read-failed",
        "extract-non-object-json-lines",
        "extract-malformed-lines-only",
        "extract-missing-usage-with-malformed-line",
        "extract-unknown-provider-and-model",
        "extract-usage-by-model-order-and-rounding",
        "extract-tool-loop-indicators",
        "parse-session-timestamp-absent",
        "parse-session-timestamp-invalid-month",
        "parse-session-timestamp-invalid-day",
        "session-in-window-both-bounds-accept",
        "session-in-window-since-reject",
        "session-in-window-until-reject",
        "session-in-window-mtime-fallback",
        "session-in-window-missing-file",
        "summarize-costs-empty",
        "summarize-costs-partial-subtotals",
        "summarize-costs-rounding",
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-log-aware-session-usage"))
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
fn extraction_reports_no_cost_provenance_for_missing_usage() {
    let record = handle(json!({
        "op": "extract_session_usage",
        "session_file": "20260802T010000-ab12cd.jsonl",
        "lines": ["{\"message\":{\"role\":\"assistant\",\"content\":\"pending\"}}"]
    }))
    .expect("valid request");
    assert_eq!(record["missing_usage"], json!(true));
    assert_eq!(record["warnings"], json!(["missing_usage"]));
    assert_eq!(record["estimated_cost_usd"], json!(null));
    // Python's `sum([])` is the integer zero, so this stays `0`, not `0.0`.
    assert_eq!(record["known_cost_usd"].to_string(), "0");
}

#[test]
fn extraction_never_reads_files_or_paths() {
    // A request that names a home-shaped path still only echoes it back: the
    // crate must not resolve, stat or open anything.
    let record = handle(json!({
        "op": "extract_session_usage",
        "session_file": "sessions/dot-4649-ab12cd.jsonl",
        "size_bytes": 0,
        "lines": []
    }))
    .expect("valid request");
    assert_eq!(
        record["session_file"],
        json!("sessions/dot-4649-ab12cd.jsonl")
    );
    assert_eq!(record["session_id"], json!("dot-4649-ab12cd"));
    assert_eq!(record["line_count"], json!(0));
    assert_eq!(record["warnings"], json!(["missing_usage"]));
}

#[test]
fn invalid_requests_are_rejected() {
    assert!(handle(json!([])).is_err());
    assert!(handle(json!({"op": "nope"})).is_err());
    assert!(handle(json!({"op": "session_id_from_path"})).is_err());
    assert!(handle(json!({"op": "session_id_from_path", "path": 5})).is_err());
    assert!(handle(json!({"op": "known_cost_usd", "row": []})).is_err());
    assert!(handle(json!({"op": "summarize_costs", "rows": {}})).is_err());
    assert!(handle(
        json!({"op": "extract_session_usage", "session_file": "a.jsonl", "lines": "not-a-list"})
    )
    .is_err());
    assert!(
        handle(json!({"op": "session_in_window", "path": "a.jsonl", "since": "yesterday"}))
            .is_err()
    );
}
