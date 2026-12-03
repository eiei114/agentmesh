use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_log_aware_agent_attribution::handle;
use serde_json::json;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn expected_of(name: &str) -> serde_json::Value {
    let path = testdata().join(format!("{name}.expected.json"));
    let text = std::fs::read_to_string(path).expect("expected file must load");
    serde_json::from_str(&text).expect("expected file must be JSON")
}

#[test]
fn matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 10, "expected coverage for all listed cases");
}

#[test]
fn fixtures_cover_every_op() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    assert!(cases
        .iter()
        .any(|case| case.input["op"] == "attribute_sessions_to_agent_tasks"));
}

#[test]
fn fixtures_cover_listed_boundary_cases() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for name in [
        "attribution-reused-vault-case",
        "attribution-duplicate-session-task-links",
        "attribution-window-only-agent",
        "attribution-zero-failure-denominator",
        "attribution-no-mapped-completions",
        "attribution-unknown-provider-and-model",
        "attribution-top-n-truncates-summary",
        "attribution-unmatched-top-sessions",
        "attribution-unmatched-token-primary-order",
        "attribution-empty-records",
        "attribution-malformed-token-total",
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
            "CARGO_BIN_EXE_agentmesh-ops-log-aware-agent-attribution"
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
fn reused_vault_case_keeps_its_python_expectations() {
    // The vault test asserts these five values on the same session and tasks,
    // with the Multica collection replaced by supplied `task_records`.
    let expected = expected_of("attribution-reused-vault-case");
    assert_eq!(expected["matched_session_count"], json!(1));
    assert_eq!(expected["matched_token_rate"], json!(1.0));
    assert_eq!(expected["raw_conversation_fields_collected"], json!(false));
    let agent = &expected["agent_summary"][0];
    assert_eq!(agent["mapped_completion_count"], json!(1));
    assert_eq!(agent["window_failure_count"], json!(1));
    assert_eq!(
        agent["window_error_code_counts"],
        json!({"other_task_error": 1})
    );
    assert_eq!(agent["total_tokens"], json!(2000));
}

#[test]
fn later_completed_at_wins_a_duplicate_session_path() {
    let expected = expected_of("attribution-duplicate-session-task-links");
    assert_eq!(expected["duplicate_session_task_links"], json!(1));
    // The second task for the path replaces the first, which was not in the
    // window, so only the later agent keeps the session.
    assert_eq!(expected["agent_summary"][0]["agent"], json!("Agent Alpha"));
    assert_eq!(expected["agent_summary"][0]["session_count"], json!(1));
    assert_eq!(expected["agent_summary"].as_array().map(Vec::len), Some(1));
}

#[test]
fn top_n_truncates_the_agent_summary_only() {
    let expected = expected_of("attribution-top-n-truncates-summary");
    assert_eq!(expected["agent_summary"].as_array().map(Vec::len), Some(1));
    assert_eq!(expected["agent_summary"][0]["agent"], json!("Agent Two"));
    // Document totals still cover every session.
    assert_eq!(expected["session_count"], json!(3));
    assert_eq!(expected["total_tokens"], json!(4000));
    assert_eq!(expected["matched_tokens"], json!(4000));
}

#[test]
fn unmatched_sessions_rank_by_tokens_then_cost() {
    let expected = expected_of("attribution-unmatched-top-sessions");
    assert_eq!(expected["unmatched_session_count"], json!(3));
    assert_eq!(
        expected["unmatched_top_sessions"][0]["session_file"],
        json!("sessions/20260829T030000-de45f0.jsonl")
    );
    assert_eq!(
        expected["unmatched_top_sessions"][1]["session_file"],
        json!("sessions/20260829T020000-cd34ef.jsonl")
    );
    // The zero-token session with unknown cost keeps no compact row.
    assert_eq!(
        expected["unmatched_top_sessions"].as_array().map(Vec::len),
        Some(2)
    );
}

#[test]
fn unmatched_sessions_rank_by_tokens_before_cost() {
    // Tokens are the primary key, exactly as Python sorts the tuple
    // `(total_tokens, estimated_cost_usd)` with `reverse=True`: a session with
    // far fewer tokens never outranks one with more, however expensive it is,
    // and a token tie is broken by the higher cost.
    let input: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            testdata().join("attribution-unmatched-token-primary-order.input.json"),
        )
        .expect("fixture input must load"),
    )
    .expect("fixture input must be JSON");
    let actual = handle(input).expect("fixture must be a valid request");
    let rows = actual["unmatched_top_sessions"]
        .as_array()
        .expect("unmatched rows must be a list");
    let files: Vec<&str> = rows
        .iter()
        .map(|row| {
            row["session_file"]
                .as_str()
                .expect("session_file must be a string")
        })
        .collect();
    assert_eq!(
        files,
        vec![
            "sessions/20260830T010000-aa11bc.jsonl",
            "sessions/20260830T020000-bb22cd.jsonl",
            "sessions/20260830T030000-cc33de.jsonl",
        ]
    );
    assert_eq!(rows[0]["total_tokens"], json!(5000));
    assert_eq!(rows[0]["estimated_cost_usd"], json!(0.001));
    assert_eq!(rows[1]["total_tokens"], json!(1000));
    assert_eq!(rows[1]["estimated_cost_usd"], json!(0.01));
    assert_eq!(rows[2]["total_tokens"], json!(1000));
    assert_eq!(rows[2]["estimated_cost_usd"], json!(0.005));
    // The most expensive unmatched session (0.9 for 100 tokens) is cut by
    // `top_n`, and the document totals still count all four sessions.
    assert!(!files.contains(&"sessions/20260830T040000-dd44ef.jsonl"));
    assert_eq!(actual["unmatched_session_count"], json!(4));
    assert_eq!(actual["unmatched_tokens"], json!(7100));
    // The fixture's Python expectation is the same ordering.
    assert_eq!(
        actual["unmatched_top_sessions"],
        expected_of("attribution-unmatched-token-primary-order")["unmatched_top_sessions"]
    );
}

#[test]
fn the_crate_stays_pure_and_rejects_malformed_requests() {
    // A request carrying only supplied records never touches disk: an unknown
    // session path still counts as a session.
    let result = handle(json!({
        "op": "attribute_sessions_to_agent_tasks",
        "session_records": [{"session_file": "C:\\Nowhere\\x.jsonl", "total_tokens": 3}],
        "task_records": []
    }))
    .expect("valid request");
    assert_eq!(result["session_count"], json!(1));
    assert_eq!(
        result["unmatched_top_sessions"][0]["total_tokens"],
        json!(3)
    );

    assert!(handle(json!({"op": "attribute_sessions_to_agent_tasks"})).is_err());
    assert!(handle(json!({
        "op": "attribute_sessions_to_agent_tasks",
        "session_records": [],
        "task_records": [],
        "top_n": 1.5
    }))
    .is_err());
}
