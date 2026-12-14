use std::path::Path;

use serde_json::Value;

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let cases = agentmesh_ops_kit::check_parity(&testdata, agentmesh_ops_work_unit_policy::handle)
        .expect("work-unit-policy cases should match Python output");
    assert!(
        cases >= 30,
        "expected coverage for admission and terminal normalization"
    );
}

#[test]
fn fixtures_cover_every_operation_and_both_decisions() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load");

    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };

    let admission = of_op("evaluate_work_unit_admission");
    assert!(!admission.is_empty(), "no admission fixture");
    for reason in [
        "single_work_unit",
        "mixed_work_unit_scope",
        "override",
        "work_unit_override_reason_missing",
    ] {
        assert!(
            admission
                .iter()
                .any(|case| case.expected["reason"] == reason),
            "no admission fixture for {reason}"
        );
    }
    assert!(admission
        .iter()
        .any(|case| case.expected["allowed"] == true));
    assert!(admission
        .iter()
        .any(|case| case.expected["allowed"] == false));
    assert!(
        admission.iter().any(|case| case.expected["categories"]
            .as_array()
            .is_some_and(|categories| categories.iter().any(|category| category == "research"))),
        "no admission fixture that detects research"
    );

    let terminal = of_op("normalize_work_unit_terminal");
    assert!(!terminal.is_empty(), "no terminal fixture");
    for signal in ["split_required", "stalled", "completed"] {
        assert!(
            terminal
                .iter()
                .any(|case| case.expected["work_unit_terminal_signal"] == signal),
            "no terminal fixture for {signal}"
        );
    }
    assert!(
        terminal
            .iter()
            .any(|case| case.expected == Value::Object(Default::default())),
        "no terminal fixture that returns an empty document"
    );
    assert!(
        terminal
            .iter()
            .any(|case| case.expected["stall_reason_code"]
                .as_str()
                .is_some_and(|code| code.chars().count() == 80)),
        "no terminal fixture that exercises the 80-code-point stall reason cap"
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        serde_json::json!({ "issue": {} }),
        serde_json::json!({ "op": "unknown" }),
        serde_json::json!({ "op": "evaluate_work_unit_admission" }),
        serde_json::json!({ "op": "evaluate_work_unit_admission", "issue": [] }),
        serde_json::json!({ "op": "normalize_work_unit_terminal", "payload": "x" }),
    ] {
        let error = agentmesh_ops_work_unit_policy::handle(request)
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}
