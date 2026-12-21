use std::path::Path;

use agentmesh_ops_kit::ParityCase;
use serde_json::{json, Value};

fn handle(request: Value) -> Result<Value, agentmesh_ops_kit::OpsError> {
    agentmesh_ops_provider_capacity_circuit_breaker::handle(request)
}

fn cases() -> Vec<ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("provider-capacity-circuit-breaker cases should match Python output");
    assert!(count >= 130, "expected the full fixture set, found {count}");
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = cases();
    for op in [
        "state_path",
        "empty_state",
        "lane_key",
        "cooldown_minutes_for",
        "fallback_for_agent",
        "circuit_status",
        "record_lane_failure",
        "record_lane_success",
        "evaluate_lane_admission",
        "evaluate_fallback_reroute",
        "mark_fallback_used",
        "apply_failure_observation",
        "apply_success_observation",
        "suggest_route_with_circuit_breaker",
        "observe_route_with_circuit_breaker",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_pin_every_reroute_decision_and_cooldown() {
    let cases = cases();
    let reroute: Vec<_> = cases
        .iter()
        .filter(|case| case.input["op"] == "evaluate_fallback_reroute")
        .collect();
    for reason in [
        "no_automatic_fallback",
        "fallback_already_used",
        "fallback_target_lane_circuit_open",
        "same_lane_reroute_forbidden",
        "circuit_not_open",
    ] {
        assert!(
            reroute.iter().any(|case| case.expected["reason"] == reason),
            "no reroute fixture for {reason}"
        );
    }
    assert!(reroute.iter().any(|case| case.expected["allow"] == true));

    // Cooldown durations: 180 minutes for provider_capacity, 60 for pi_boot.
    let opened: Vec<_> = cases
        .iter()
        .filter(|case| {
            case.input["op"] == "record_lane_failure"
                && case.expected["result"]["opened_circuit"] == true
        })
        .collect();
    assert!(opened.iter().any(|case| {
        case.expected["result"]["circuit_reason"] == "provider_capacity_consecutive_threshold"
    }));
    assert!(opened
        .iter()
        .any(|case| case.expected["result"]["circuit_reason"] == "pi_boot_consecutive_threshold"));

    // Every mapped fallback agent has a fixture, plus the substring and default ones.
    let targets: Vec<&Value> = cases
        .iter()
        .filter(|case| case.input["op"] == "fallback_for_agent")
        .map(|case| &case.expected[0])
        .collect();
    for target in [
        "Cursor Composer Builder",
        "Pi Spark Scout",
        "Codex Spark Patch Runner",
        "Pi Spark Router",
    ] {
        assert!(
            targets.contains(&&json!(target)),
            "no fallback fixture for {target}"
        );
    }
    assert!(
        targets.contains(&&Value::Null),
        "no no-automatic-fallback fixture"
    );
}

#[test]
fn observe_route_leaves_the_input_state_alone() {
    let cases = cases();
    let observed: Vec<_> = cases
        .iter()
        .filter(|case| case.input["op"] == "observe_route_with_circuit_breaker")
        .collect();
    assert!(observed.iter().any(|case| case.expected["rerouted"] == true
        && case.expected.get("state_after_fallback").is_some()));
    for case in &observed {
        let before = case.input.clone();
        let _ = handle(case.input.clone()).expect("observe should succeed");
        assert_eq!(before, case.input);
        if case.expected["rerouted"] != true {
            assert!(
                case.expected.get("state_after_fallback").is_none(),
                "{} must not carry state_after_fallback",
                case.name
            );
        }
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let now = "2026-07-14T12:00:00+09:00";
    for request in [
        Value::Null,
        json!([]),
        json!({ "state": {} }),
        json!({ "op": 3 }),
        json!({ "op": "unknown" }),
        json!({ "op": "lane_key", "agent_name": 5 }),
        json!({ "op": "cooldown_minutes_for" }),
        json!({ "op": "circuit_status", "record": {} }),
        json!({ "op": "circuit_status", "record": {}, "now": "not a date" }),
        json!({ "op": "circuit_status", "record": [1], "now": now }),
        json!({ "op": "record_lane_success", "lane": "a::b", "now": now }),
        json!({ "op": "record_lane_success", "state": [], "lane": "a::b", "now": now }),
        json!({ "op": "apply_failure_observation", "state": {}, "now": now }),
        json!({ "op": "apply_failure_observation", "state": {}, "observation": {}, "now": now }),
        json!({ "op": "evaluate_lane_admission", "state": {}, "now": now }),
    ] {
        let error = handle(request).expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}

#[test]
fn malformed_stored_state_is_a_failure_not_a_panic() {
    let now = "2026-07-14T12:00:00+09:00";
    for request in [
        json!({ "op": "evaluate_lane_admission", "state": { "lanes": [1] }, "lane": "a::b", "now": now }),
        json!({ "op": "evaluate_lane_admission", "state": { "lanes": { "a::b": "x" } }, "lane": "a::b", "now": now }),
        json!({ "op": "record_lane_success", "state": { "lanes": [] }, "lane": "a::b", "now": now }),
        json!({ "op": "circuit_status", "record": { "consecutive_failures": "abc" }, "now": now }),
        json!({ "op": "circuit_status", "record": { "consecutive_failures": [1] }, "now": now }),
    ] {
        let error = handle(request).expect_err("request should fail");
        assert_eq!(error.kind.as_str(), "failed");
    }
}

#[test]
fn the_crate_has_no_io_dependencies() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("manifest should read");
    for forbidden in ["tokio", "reqwest", "std-process", "git2", "agentmesh-host"] {
        assert!(
            !manifest.contains(forbidden),
            "{forbidden} must not be a dependency"
        );
    }
}
