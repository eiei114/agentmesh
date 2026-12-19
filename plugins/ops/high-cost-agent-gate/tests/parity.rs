use std::collections::BTreeSet;
use std::path::Path;

use agentmesh_ops_high_cost_agent_gate::{
    handle, POLICY_REL_PATH, SCHEMA_VERSION, TERMINAL_FAILURE_STATUSES,
};
use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

fn of_op(op: &str) -> Vec<agentmesh_ops_kit::ParityCase> {
    cases()
        .into_iter()
        .filter(|case| case.input["op"] == op)
        .collect()
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("high-cost-agent-gate cases should match Python output");
    assert!(count >= 160, "expected the full fixture set, got {count}");
}

#[test]
fn constants_are_the_python_constants() {
    assert_eq!(
        POLICY_REL_PATH,
        "4_Project/Multica-Agent-Strategy/Registry/high-cost-agent-policy.json"
    );
    assert_eq!(SCHEMA_VERSION, 1);
    assert_eq!(TERMINAL_FAILURE_STATUSES, ["failed", "error"]);
}

#[test]
fn fixtures_cover_every_policy_error_message() {
    let messages: BTreeSet<String> = of_op("validate_policy")
        .iter()
        .filter_map(|case| case.expected["error"]["message"].as_str())
        .map(|message| {
            message
                .replace("Codex Release Engineer", "<agent>")
                .replace("Broken Agent", "<agent>")
        })
        .collect();
    for expected in [
        "high-cost policy must be a JSON object",
        "high-cost policy schema_version mismatch",
        "high-cost policy agents must be a non-empty object",
        "high-cost policy contains an invalid agent entry",
        "high-cost policy <agent>.fallback_agents must be a non-empty list",
        "high-cost policy <agent>.allowed_admission_modes must be a non-empty list",
        "high-cost policy <agent>.required_failed_agents must be a list of non-empty names",
        "high-cost policy <agent>.required_failed_agents is required for after_cheaper_failures",
    ] {
        assert!(messages.contains(expected), "no fixture for: {expected}");
    }
    assert!(
        of_op("validate_policy")
            .iter()
            .all(|case| case.expected["error"].is_null()
                || case.expected["error"]["kind"] == "failed")
    );
    assert!(of_op("validate_policy")
        .iter()
        .any(|case| case.expected["agents"].is_object()));
}

#[test]
fn fixtures_cover_every_admission_reason() {
    let reasons: BTreeSet<String> = of_op("evaluate_high_cost_admission")
        .iter()
        .filter_map(|case| case.expected["reason"].as_str())
        .map(|reason| reason.split(':').next().unwrap().to_owned())
        .collect();
    // `explicit_override_mode_missing` and `cheaper_failure_mode_missing` are
    // unreachable through the public ops: the caller only reaches those checks
    // when the mode metadata already equals the matching mode.
    for reason in [
        "not_high_cost_agent",
        "high_cost_admission_missing",
        "high_cost_admission_mode_not_allowed",
        "explicit_override_not_approved",
        "explicit_override_reason_missing",
        "explicit_override_scope_mismatch",
        "explicit_override_expired",
        "explicit_issue_scoped_override",
        "cheaper_failure_evidence_missing",
        "cheaper_failure_missing",
        "cheaper_failure_incomplete",
        "cheaper_failure_run_reused",
        "cheaper_failure_agent_reused",
        "cheaper_failure_run_unverified",
        "cheaper_failure_run_agent_mismatch",
        "cheaper_failure_agent_identity_unverified",
        "cheaper_failure_code_mismatch",
        "both_cheaper_lanes_failed",
    ] {
        assert!(reasons.contains(reason), "no fixture for reason {reason}");
    }
}

#[test]
fn fixtures_cover_both_admission_outcomes_for_every_mode() {
    let evaluations = of_op("evaluate_high_cost_admission");
    for mode in ["explicit_override", "after_cheaper_failures"] {
        for admitted in [true, false] {
            assert!(
                evaluations.iter().any(|case| {
                    case.expected["admission_mode"] == mode && case.expected["admitted"] == admitted
                }),
                "no fixture for mode {mode} admitted={admitted}"
            );
        }
    }
    assert!(evaluations
        .iter()
        .any(|case| case.expected["admission_mode"].is_null()));
}

#[test]
fn fixtures_cover_every_failure_code_source() {
    let evaluations = of_op("evaluate_high_cost_admission");
    let admitted_codes = |code: &str| {
        evaluations.iter().any(|case| {
            case.expected["reason"] == "both_cheaper_lanes_failed"
                && case.input["issue"]["metadata"]["high_cost_failure_evidence"]
                    .to_string()
                    .contains(code)
        })
    };
    for code in [
        "provider_capacity",
        "provider_auth",
        "runtime_offline",
        "extension_load",
        "watchdog_idle",
    ] {
        assert!(
            admitted_codes(code),
            "no admitted fixture for classifier code {code}"
        );
    }
}

#[test]
fn fixtures_cover_every_route_hint_branch() {
    let guards = of_op("guard_route_hint");
    let hint = |case: &agentmesh_ops_kit::ParityCase| case.expected.clone();
    assert!(guards
        .iter()
        .any(|case| hint(case)["high_cost_admission_blocked"] == true
            && hint(case)["route_reason"]
                .as_str()
                .is_some_and(|reason| reason.starts_with("high_cost_gate:"))));
    assert!(guards
        .iter()
        .any(|case| hint(case)["high_cost_admission"]["admitted"] == true
            && hint(case)["high_cost_admission"]["applicable"] == true
            && hint(case).get("high_cost_admission_blocked").is_none()
            && hint(case)["route_reason"] == "legacy route"));
    assert!(guards
        .iter()
        .any(|case| hint(case)["high_cost_admission"]["applicable"] == false));
    assert!(guards
        .iter()
        .any(|case| hint(case)["error"]["kind"] == "failed"));
}

#[test]
fn denied_route_rewrite_is_pinned() {
    let result = handle(json!({
        "op": "guard_route_hint",
        "issue": { "identifier": "SYN-1", "metadata": {} },
        "runs": [],
        "route_hint": {
            "suggested_agent": "Expensive",
            "alternative_agents": ["Alt", "Cheap", "Expensive", "Alt", "Other High"],
            "route_reason": "legacy",
        },
        "policy": {
            "schema_version": 1,
            "agents": {
                "Expensive": {
                    "fallback_agents": ["Cheap", "Cheaper"],
                    "required_failed_agents": [],
                    "allowed_admission_modes": ["explicit_override"],
                },
                "Other High": {
                    "fallback_agents": ["Cheap"],
                    "required_failed_agents": [],
                    "allowed_admission_modes": ["explicit_override"],
                },
            },
        },
    }))
    .expect("guarded");
    assert_eq!(result["suggested_agent"], "Cheap");
    assert_eq!(result["alternative_agents"], json!(["Cheaper", "Alt"]));
    assert_eq!(
        result["route_reason"],
        "high_cost_gate:high_cost_admission_missing"
    );
    assert_eq!(result["high_cost_admission_blocked"], true);
    assert_eq!(
        result["high_cost_admission"]["reason"],
        "high_cost_admission_missing"
    );
}

#[test]
fn the_ports_never_touch_the_policy_file() {
    let source = include_str!("../src/lib.rs");
    for forbidden in [
        "std::fs",
        "std::process",
        "std::net",
        "SystemTime",
        "Instant::now",
        "OffsetDateTime::now",
    ] {
        assert!(
            !source.contains(forbidden),
            "lib.rs must not use {forbidden}"
        );
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let policy = json!({
        "schema_version": 1,
        "agents": { "High": {
            "fallback_agents": ["Low"],
            "required_failed_agents": [],
            "allowed_admission_modes": ["explicit_override"],
        } },
    });
    let evaluate = |extra: Value| {
        let mut request = json!({
            "op": "evaluate_high_cost_admission",
            "issue": { "identifier": "SYN-1", "metadata": {} },
            "suggested_agent": "High",
            "runs": [],
            "policy": policy,
        });
        for (key, value) in extra.as_object().unwrap() {
            request[key] = value.clone();
        }
        request
    };
    let guard = |extra: Value| {
        let mut request = json!({
            "op": "guard_route_hint",
            "issue": { "identifier": "SYN-1", "metadata": {} },
            "runs": [],
            "route_hint": { "suggested_agent": "High" },
            "policy": policy,
        });
        for (key, value) in extra.as_object().unwrap() {
            request[key] = value.clone();
        }
        request
    };
    for request in [
        Value::Null,
        json!([]),
        json!("validate_policy"),
        json!({}),
        json!({ "op": 1 }),
        json!({ "op": "unknown" }),
        json!({ "op": "validate_policy" }),
        json!({ "op": "evaluate_high_cost_admission" }),
        json!({ "op": "guard_route_hint" }),
        evaluate(json!({ "issue": [] })),
        evaluate(json!({ "issue": null })),
        evaluate(json!({ "runs": {} })),
        evaluate(json!({ "runs": ["run"] })),
        evaluate(json!({ "runs": null })),
        evaluate(
            json!({ "policy": null, "op": "evaluate_high_cost_admission", "agent_name_by_id": [] }),
        ),
        evaluate(json!({ "agent_name_by_id": ["x"] })),
        evaluate(json!({ "agent_name_by_id": "x" })),
        evaluate(json!({ "now": 5 })),
        evaluate(json!({ "suggested_agent": 1.5 })),
        evaluate(json!({ "suggested_agent": ["High"] })),
        evaluate(json!({ "issue": { "identifier": 1.5, "metadata": {
            "high_cost_admission_mode": "explicit_override", "high_cost_admission_approved": true,
            "high_cost_admission_reason": "r", "high_cost_admission_scope": "x" } } })),
        evaluate(json!({ "issue": { "metadata": { "high_cost_admission_mode": 1.5 } } })),
        evaluate(json!({ "issue": { "metadata": { "high_cost_admission_mode": ["x"] } } })),
        guard(json!({ "route_hint": [] })),
        guard(json!({ "route_hint": null })),
        guard(json!({ "route_hint": { "suggested_agent": 1.5 } })),
        guard(json!({ "route_hint": { "alternative_agents": "Low" } })),
        guard(json!({ "route_hint": { "alternative_agents": { "a": 1 } } })),
        guard(json!({ "route_hint": { "alternative_agents": [1.5] } })),
        guard(json!({ "route_hint": { "alternative_agents": [["Low"]] } })),
        guard(json!({ "now": [] })),
    ] {
        let error = handle(request.clone()).expect_err(&format!("{request} should be rejected"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

#[test]
fn policy_failure_is_failed_never_admitted() {
    for op in ["evaluate_high_cost_admission", "guard_route_hint"] {
        let error = handle(json!({
            "op": op,
            "issue": { "identifier": "SYN-1", "metadata": {} },
            "runs": [],
            "route_hint": {},
            "suggested_agent": "High",
            "policy": { "schema_version": 1, "agents": {} },
        }))
        .expect_err("empty agents must fail closed");
        assert_eq!(error.kind.as_str(), "failed");
        assert_eq!(
            error.message,
            "high-cost policy agents must be a non-empty object"
        );
    }
}
