use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_log_aware_recommendations::handle;
use serde_json::json;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 45, "expected coverage for all ported helpers");
}

#[test]
fn fixtures_cover_every_op() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for op in [
        "nearest_rank_percentile",
        "summarize_work_unit_events",
        "score_log_aware_recommendations",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_cover_every_branch_and_near_miss() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for name in [
        "percentile-empty-list",
        "percentile-negative-clamps-to-zero",
        "percentile-float-truncates-toward-zero",
        "percentile-boolean-true",
        "work-unit-blank-and-whitespace-signals-ignored",
        "work-unit-override-requires-literal-true",
        "work-unit-missing-admission-split-count",
        "work-unit-negative-samples-excluded",
        "work-unit-float-samples-truncate",
        "score-token-hotspot-cost-text",
        "score-no-candidate-churn",
        "score-no-candidate-near-miss",
        "score-duplicate-cache-opportunity",
        "score-duplicate-prevented-near-miss",
        "score-scan-budget-hotspot",
        "score-scan-budget-near-miss",
        "score-coderabbit-prefilter-effective",
        "score-coderabbit-prefilter-measurement-below-threshold",
        "score-handoff-cooldown-effective",
        "score-handoff-cooldown-near-miss",
        "score-orphan-sessions",
        "score-live-local-usage-mismatch",
        "score-daemon-health-noise",
        "score-daemon-health-action",
        "score-work-unit-split-pressure",
        "score-productive-stall",
        "score-agent-cost-hotspot-top3-slice",
        "score-agent-attribution-gap",
        "score-agent-attribution-gap-near-miss",
        "score-window-error-code-counts",
        "score-window-error-code-tie-keeps-key-order",
        "score-window-error-code-near-miss",
        "score-boost-overtakes-raw-rank",
        "score-boost-truncates-before-sorting",
        "score-top-n-truncation",
        "score-empty-inputs",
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
            "CARGO_BIN_EXE_agentmesh-ops-log-aware-recommendations"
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
fn the_rank_key_never_reaches_the_result() {
    let rows = handle(json!({
        "op": "score_log_aware_recommendations",
        "controller_summary": {
            "alpha-controller": {"total_tokens": 500},
            "beta-controller": {"total_tokens": 400},
        },
    }))
    .expect("valid request");
    let rows = rows.as_array().expect("a list of recommendations");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert!(row.get("rank_key").is_none(), "{row}");
    }
}

#[test]
fn the_boost_is_truncated_before_the_sort() {
    // `int(float(rank_key) * 1.15)` is 5, not 6: the plain row with 6 wins.
    let rows = handle(json!({
        "op": "score_log_aware_recommendations",
        "controller_summary": {
            "coderabbit-monitor": {"duplicate_prevented_count": 5},
            "zeta-plain": {"total_tokens": 6},
        },
    }))
    .expect("valid request");
    assert_eq!(rows[0]["controller"], json!("zeta-plain"));
    assert_eq!(rows[1]["controller"], json!("coderabbit-monitor"));
}

#[test]
fn the_rank_epsilon_keeps_the_last_value_in_range() {
    let result = handle(json!({
        "op": "nearest_rank_percentile",
        "values": [1, 2, 3, 4, 5],
        "percentile": 0.95,
    }))
    .expect("valid request");
    assert_eq!(result, json!(5));
}

#[test]
fn the_crate_is_pure_and_rejects_malformed_requests() {
    assert!(handle(json!([])).is_err());
    assert!(handle(json!({"op": "nope"})).is_err());
    assert!(handle(json!({"op": "summarize_work_unit_events"})).is_err());
    assert!(handle(json!({"op": "summarize_work_unit_events", "events": {}})).is_err());
    assert!(handle(json!({"op": "summarize_work_unit_events", "events": [{}]})).is_ok());
    assert!(handle(json!({"op": "nearest_rank_percentile", "values": []})).is_err());
    assert!(handle(json!({
        "op": "nearest_rank_percentile",
        "values": [],
        "percentile": "high"
    }))
    .is_err());
    assert!(handle(json!({"op": "score_log_aware_recommendations"})).is_err());
    assert!(handle(json!({
        "op": "score_log_aware_recommendations",
        "controller_summary": []
    }))
    .is_err());
    assert!(handle(json!({
        "op": "score_log_aware_recommendations",
        "controller_summary": {},
        "top_n": -1
    }))
    .is_err());
    // The request names a home-shaped path only as data; nothing is resolved or
    // opened, because a synthetic issue key is echoed back unchanged.
    let rows = handle(json!({
        "op": "score_log_aware_recommendations",
        "controller_summary": {},
        "session_join": {"orphan_session_count": 1},
    }))
    .expect("valid request");
    assert_eq!(rows[0]["controller"], json!("session-inventory"));
}
