use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load")
}

#[test]
fn python_fixtures_match() {
    let count = agentmesh_ops_kit::check_parity(
        &testdata(),
        agentmesh_ops_docs_implementation_contract::handle,
    )
    .expect("docs-implementation-contract cases should match Python output");
    assert!(count >= 150, "expected broad branch coverage, got {count}");
}

#[test]
fn exit_codes_match_python() {
    let text = std::fs::read_to_string(testdata().join("exit-codes.json")).unwrap();
    let codes: serde_json::Map<String, Value> = serde_json::from_str(&text).unwrap();
    for case in cases() {
        let expected = codes
            .get(&case.name)
            .map_or(0, |code| code.as_u64().expect("exit code is a number"));
        let (document, code) = agentmesh_ops_docs_implementation_contract::respond_with_status(
            &case.input.to_string(),
        );
        assert_eq!(u64::from(code), expected, "exit code of {}", case.name);
        assert_eq!(document, case.expected, "document of {}", case.name);
    }
    assert!(
        codes.values().any(|code| code == 1),
        "no fixture exits 1 with violations"
    );
    assert!(
        codes.values().any(|code| code == 2),
        "no fixture exits 2 with a format failure"
    );
}

fn violations_of(case: &agentmesh_ops_kit::ParityCase) -> Vec<Value> {
    let from_list = case.expected.as_array().cloned();
    let from_main = case.expected["violations"].as_array().cloned();
    from_list.or(from_main).unwrap_or_default()
}

fn codes_in(cases: &[agentmesh_ops_kit::ParityCase]) -> BTreeSet<String> {
    cases
        .iter()
        .flat_map(violations_of)
        .map(|violation| violation["code"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn fixtures_cover_every_violation_code() {
    // Seven kinds, each with a documented-only and an implemented-only code,
    // plus `count_mismatch`: fifteen codes in all.
    let mut expected: BTreeSet<String> = BTreeSet::new();
    for kind in [
        "command",
        "option",
        "precondition",
        "field",
        "target",
        "route",
        "count",
    ] {
        expected.insert(format!("documented_{kind}_not_implemented"));
        expected.insert(format!("implemented_{kind}_not_documented"));
    }
    expected.insert("count_mismatch".to_owned());
    assert_eq!(expected.len(), 15);
    assert_eq!(codes_in(&cases()), expected);
}

#[test]
fn fixtures_pin_both_precondition_subject_prefixes() {
    let subjects: Vec<String> = cases()
        .iter()
        .flat_map(violations_of)
        .filter(|violation| {
            violation["code"]
                .as_str()
                .is_some_and(|code| code.contains("_precondition_"))
        })
        .map(|violation| violation["subject"].as_str().unwrap().to_owned())
        .collect();
    assert!(subjects.contains(&"run requires docs_only".to_owned()));
    assert!(subjects.contains(&"run requires impl_only".to_owned()));
    assert!(subjects.contains(&"docs_only".to_owned()));
    assert!(subjects.contains(&"impl_only".to_owned()));
}

#[test]
fn fixtures_carry_string_integer_and_null_values() {
    let violations: Vec<Value> = cases().iter().flat_map(violations_of).collect();
    for side in ["documented", "implemented"] {
        assert!(
            violations.iter().any(|v| v[side].is_string()),
            "{side} string"
        );
        assert!(violations.iter().any(|v| v[side].is_null()), "{side} null");
        assert!(
            violations
                .iter()
                .any(|v| v[side].is_i64() || v[side].is_u64()),
            "{side} integer"
        );
    }
    assert!(
        violations
            .iter()
            .all(|v| !v["documented"].is_f64() && !v["implemented"].is_f64()),
        "no violation value may be a float"
    );
}

#[test]
fn fixtures_cover_documents_and_schema_version_branches() {
    let cases = cases();
    let message_of = |name: &str| -> String {
        cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("no fixture {name}"))
            .expected["error"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(message_of("load-markdown-zero-fences").contains("exactly one"));
    assert!(message_of("load-markdown-two-fences").contains("exactly one"));
    assert_eq!(
        message_of("normalize-wrong-schema-version"),
        "schema_version must be 'docs-implementation-contract.v1'"
    );
    let missing = cases
        .iter()
        .find(|case| case.name == "normalize-missing-schema-version")
        .unwrap();
    assert_eq!(
        missing.expected["schema_version"],
        "docs-implementation-contract.v1"
    );
    assert_eq!(
        message_of("normalize-counts-bool-refused"),
        "counts.flag must be an integer"
    );
    for name in ["load-json-text", "load-markdown-one-fence"] {
        let case = cases.iter().find(|case| case.name == name).unwrap();
        assert_eq!(case.expected["name"], "work-agent-pr-handoff", "{name}");
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "contract": {} }),
        json!({ "op": 5 }),
        json!({ "op": "unknown" }),
        json!({ "op": "normalize_contract" }),
        json!({ "op": "load_contract" }),
        json!({ "op": "load_contract", "text": 5 }),
        json!({ "op": "load_contract", "text": "{}", "label": 5 }),
        json!({ "op": "lint_docs_implementation_contract", "documented": {} }),
        json!({ "op": "assert_docs_implementation_contract", "implemented": {} }),
        json!({ "op": "main" }),
        json!({ "op": "main", "documented": {} }),
        json!({ "op": "main", "documented": {}, "documented_text": "{}", "implemented": {} }),
        json!({ "op": "main", "documented_text": 5, "implemented": {} }),
    ] {
        let error = agentmesh_ops_docs_implementation_contract::handle(request.clone())
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

#[test]
fn contract_format_failures_are_not_rewritten_as_invalid_requests() {
    let (document, code) = agentmesh_ops_docs_implementation_contract::respond_with_status(
        r#"{"op":"normalize_contract","contract":[]}"#,
    );
    assert_eq!(code, 2);
    assert_eq!(
        document,
        json!({
            "ok": false,
            "error_code": "contract_format",
            "error": "contract root must be a JSON object"
        })
    );
    let (document, code) =
        agentmesh_ops_docs_implementation_contract::respond_with_status("not json");
    assert_eq!(code, 2);
    assert_eq!(document["error"]["kind"], "invalid_request");
}
