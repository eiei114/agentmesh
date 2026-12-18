use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases =
        agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_okf_decision_contract::handle)
            .expect("okf-decision-contract cases should match Python output");
    assert!(cases >= 100, "expected full branch coverage, got {cases}");
}

#[test]
fn fixtures_cover_every_operation_status_and_error() {
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };

    let normalize = of_op("normalize_decision_metadata");
    for status in ["candidate", "adopted", "rejected", "deferred", "superseded"] {
        assert!(
            normalize
                .iter()
                .any(|case| case.expected["decision_status"] == status),
            "no normalize fixture for {status}"
        );
    }
    for mode in ["auto", "human", "candidate"] {
        assert!(
            normalize
                .iter()
                .any(|case| case.expected["adoption_mode"] == mode),
            "no normalize fixture for adoption_mode {mode}"
        );
    }
    for impact in [
        "normal",
        "security",
        "legal",
        "paid",
        "production",
        "irreversible",
    ] {
        assert!(
            normalize
                .iter()
                .any(|case| case.expected["impact"] == impact),
            "no normalize fixture for impact {impact}"
        );
    }
    for message in [
        "invalid decision_status: ",
        "invalid decision_kind: ",
        "invalid recorded_by: ",
        "invalid review_status: ",
        "invalid adoption_mode: ",
        "candidate Decision Record must use adoption_mode: candidate",
        "adopted Decision Record cannot use adoption_mode: candidate",
        "invalid impact: ",
    ] {
        assert!(
            cases
                .iter()
                .any(|case| case.expected["error"]["kind"] == "failed"
                    && case.expected["error"]["message"]
                        .as_str()
                        .is_some_and(|text| text.starts_with(message))),
            "no fixture for error {message}"
        );
    }

    let serves = of_op("serves_default");
    assert!(serves.iter().any(|case| case.expected == json!(true)));
    assert!(serves.iter().any(|case| case.expected == json!(false)));
    assert!(!of_op("_decision_status").is_empty(), "no helper fixture");
    assert!(!of_op("_string_tuple").is_empty(), "no helper fixture");
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "frontmatter": {} }),
        json!({ "op": "unknown" }),
        json!({ "op": 7 }),
        json!({ "op": "normalize_decision_metadata" }),
        json!({ "op": "normalize_decision_metadata", "frontmatter": [] }),
        json!({ "op": "normalize_decision_metadata", "frontmatter": { "recorded_by": 3 } }),
        json!({ "op": "normalize_decision_metadata", "frontmatter": { "source_refs": {} } }),
        json!({ "op": "normalize_decision_metadata", "frontmatter": { "source_refs": [[]] } }),
        json!({ "op": "serves_default", "metadata": "x" }),
        json!({ "op": "serves_default" }),
        json!({ "op": "_decision_status", "frontmatter": { "status": 1 } }),
        json!({ "op": "_string_tuple" }),
        json!({ "op": "_string_tuple", "value": 1.5 }),
    ] {
        let error = agentmesh_ops_okf_decision_contract::handle(request.clone())
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
