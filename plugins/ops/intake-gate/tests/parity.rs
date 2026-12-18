use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases = agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_intake_gate::handle)
        .expect("intake-gate cases should match Python output");
    assert!(
        cases >= 130,
        "expected the full fixture matrix, got {cases}"
    );
}

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load")
}

fn case(name: &str) -> agentmesh_ops_kit::ParityCase {
    cases()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("missing fixture {name}"))
}

fn run(request: Value) -> Value {
    agentmesh_ops_intake_gate::handle(request).expect("request should be accepted")
}

/// Every vault test in `test_intake_gate.py` keeps a fixture.
#[test]
fn fixtures_cover_the_fourteen_vault_cases() {
    let names: Vec<String> = cases().into_iter().map(|c| c.name).collect();
    for prefix in [
        "run-empty-project-disables-only-enabled-schedule-triggers",
        "run-member-assigned-backlog-does-not-open",
        "run-open-dependency-pr-keeps-oss-project-open",
        "run-weekly-lane-ignores-dependency-prs-but-not-backlog",
        "run-reopened-project-gets-back-exactly-the-gated-triggers",
        "run-steady-state-makes-no-writes",
        "run-dry-run-writes-nothing",
        "run-unreadable-backlog-reopens-everything-and-closes-nothing",
        "run-github-failure-opens-repo-projects-but-gates-ops-by-backlog",
        "run-unreadable-autopilot-list-changes-nothing",
        "run-disabled-policy-releases-everything",
        "run-paused-intake-gets-its-triggers-back",
        "run-failed-disable-is-remembered",
        "repo_name-https-mixed-case",
    ] {
        assert!(names.iter().any(|n| n == prefix), "no fixture {prefix}");
    }
}

fn updates(output: &Value) -> usize {
    output["calls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["argv"][1] == "trigger-update")
        .count()
}

#[test]
fn only_enabled_schedule_triggers_are_closed() {
    let out = case("run-non-schedule-and-disabled-triggers-are-never-touched").expected;
    assert_eq!(
        out["state"]["gated"]["ap-a"]["triggers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(out["state"]["gated"]["ap-a"]["triggers"][0]["id"], "t-on");
    let live = out["triggers"]["ap-a"].as_array().unwrap();
    let enabled = |id: &str| live.iter().find(|t| t["id"] == id).unwrap()["enabled"].clone();
    assert_eq!(enabled("t-hook"), json!(true));
    assert_eq!(enabled("t-api"), json!(true));
    assert_eq!(enabled("t-on"), json!(false));
}

#[test]
fn steady_state_and_dry_run_write_nothing() {
    for name in [
        "run-steady-state-makes-no-writes",
        "run-dry-run-writes-nothing",
    ] {
        let out = case(name).expected;
        assert_eq!(updates(&out), 0, "{name}");
    }
    let dry = case("run-dry-run-writes-nothing").expected;
    assert_eq!(dry["state"]["gated"], json!({}));
}

#[test]
fn weekly_lane_still_opens_on_backlog_only() {
    let out = case("run-weekly-lane-ignores-dependency-prs-but-not-backlog").expected;
    let closed: Vec<&Value> = out["result"]["closed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["autopilot"])
        .collect();
    assert!(closed.contains(&&json!("ap-a")), "{closed:?}");
    assert!(!closed.contains(&&json!("ap-b")), "{closed:?}");
}

#[test]
fn open_reasons_keep_their_check_order() {
    let reason = |name: &str| case(name).expected;
    assert_eq!(
        reason("why_open-backlog-unreadable-wins"),
        json!("backlog_unreadable")
    );
    assert_eq!(
        reason("why_open-backlog-beats-weekly-lane"),
        json!("backlog")
    );
    assert_eq!(
        reason("why_open-weekly-lane-closes-before-repo-check"),
        Value::Null
    );
    assert_eq!(reason("why_open-repo-unreadable"), json!("repo_unreadable"));
    assert_eq!(
        reason("why_open-dependency-unreadable"),
        json!("dependency_unreadable")
    );
    assert_eq!(reason("why_open-dependency-pr"), json!("dependency_pr"));
    assert_eq!(reason("why_open-closed"), Value::Null);
}

#[test]
fn change_budget_is_shared_and_counts_successful_updates_only() {
    let shared = case("run-close-budget-shared-across-autopilots").expected;
    assert_eq!(updates(&shared), 4);
    let counted = case("run-close-budget-counts-only-successful-updates").expected;
    // The failed first update does not use the budget, so two more still land.
    assert_eq!(updates(&counted), 3);
    let release = case("run-release-budget-exhaustion-leaves-the-rest-held").expected;
    assert_eq!(
        release["result"]["opened"][0]["action"],
        "partially_released"
    );
}

#[test]
fn trigger_is_remembered_before_the_write() {
    let out = case("run-close-update-raises-and-trigger-stays-remembered").expected;
    assert_eq!(out["state"]["gated"]["ap-a"]["triggers"][0]["id"], "t-a1");
    let out = case("run-failed-disable-is-remembered").expected;
    assert_eq!(out["state"]["gated"]["ap-a"]["triggers"][0]["id"], "t-a1");
    let out = case("run-close-readback-mismatch-forgets-the-trigger").expected;
    assert!(out["state"]["gated"].get("ap-a").is_none());
}

#[test]
fn safe_cuts_errors_at_two_hundred_characters() {
    let out = case("run-close-error-message-is-cut-at-200-characters").expected;
    let error = out["result"]["errors"][0].as_str().unwrap();
    assert_eq!(error.chars().count(), 200);
    assert!(!error.contains("TAIL"));
    let out = case("run-close-error-message-multibyte-cut").expected;
    assert_eq!(
        out["result"]["errors"][0].as_str().unwrap().chars().count(),
        200
    );
    let out = case("run-autopilot-list-error-message-is-cut-at-200-characters").expected;
    let error = out["result"]["error"].as_str().unwrap();
    assert_eq!(error.chars().count(), "autopilot_list_failed: ".len() + 200);
}

#[test]
fn crate_does_not_read_a_clock_or_the_filesystem() {
    let source = include_str!("../src/lib.rs");
    for forbidden in [
        "SystemTime",
        "Instant",
        "std::fs",
        "std::process",
        "std::net",
        "std::env",
    ] {
        assert!(
            !source.contains(forbidden),
            "lib.rs must not use {forbidden}"
        );
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({"op": 3}),
        json!({"op": "unknown"}),
        json!({"op": "repo_name"}),
        json!({"op": "rows", "value": [], "key": 3}),
        json!({"op": "run"}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00"}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00+00:00", "cfg": []}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00+00:00", "state": {"gated": []}}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00+00:00", "cfg": {"title_prefix": 1}}),
        json!({"op": "run", "apply": 1, "now": "2026-12-05T10:00:00+00:00"}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00+00:00", "reads": {"autopilots": 5}}),
        json!({"op": "run", "apply": true, "now": "2026-12-05T10:00:00+00:00", "reads": {"autopilots": {"ok": {"autopilots": []}}}, "triggers": {"a": [{"kind": "schedule"}]}}),
        json!({"op": "why_open", "project_id": 1}),
    ] {
        let error = agentmesh_ops_intake_gate::handle(request.clone())
            .expect_err(&format!("request should be rejected: {request}"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

#[test]
fn unscripted_reads_are_invalid_requests() {
    let mut request = case("run-dry-run-writes-nothing").input;
    request["reads"]["resources"] = json!({});
    let error = agentmesh_ops_intake_gate::handle(request).unwrap_err();
    assert_eq!(error.kind.as_str(), "invalid_request");
    assert!(run(case("repo_name-null").input).is_null());
}
