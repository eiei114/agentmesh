use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, OpsError};
use agentmesh_ops_review_guardrail_classifier::{classify, handle, GUARDRAIL_RULES};
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases = check_parity(&testdata(), handle).expect("guardrail classifier cases should match");
    assert!(cases >= 40, "expected the full fixture set, got {cases}");
}

#[test]
fn fixtures_cover_every_guardrail_key() {
    let cases = load_parity_cases(&testdata()).expect("fixtures should load");
    for (key, _) in GUARDRAIL_RULES {
        assert!(
            cases
                .iter()
                .any(|case| case.expected["normalized_guardrail_key"] == *key),
            "no parity fixture lands on {key}"
        );
    }
    assert!(
        cases
            .iter()
            .any(|case| case.expected["normalized_guardrail_key"] == "unclassified"),
        "no parity fixture exercises the unclassified fallback"
    );
    assert!(
        cases
            .iter()
            .any(|case| case.expected["immediate_candidate"] == true),
        "no parity fixture exercises the immediate-risk branch"
    );
    let path_matches = |key: &str| {
        cases.iter().any(|case| {
            let flagged = case.expected["classification_matches"]
                .as_array()
                .is_some_and(|matches| {
                    matches
                        .iter()
                        .any(|item| item.as_str().is_some_and(|item| item.starts_with("path:")))
                });
            flagged && case.expected["normalized_guardrail_key"] == key
        })
    };
    assert!(
        path_matches("G10-behavioral-test-contract"),
        "no tests/ path hint fixture"
    );
    assert!(
        path_matches("G8-ci-workflow-permissions"),
        "no workflow path hint fixture"
    );
}

/// A tie on match count must resolve to the lower table index, and the fixture
/// that pins it must really tie: `version` is G1's term, `fallback` is G5's.
#[test]
fn tie_resolves_to_the_lower_table_index() {
    let result = classify(&[json!("version fallback")]).expect("scalar values are accepted");
    assert_eq!(result.key, "G1-release-state-consistency");
    assert_eq!(result.matches, ["version"]);
    let text = "version fallback";
    let g1 = GUARDRAIL_RULES[0]
        .1
        .iter()
        .filter(|term| text.contains(**term))
        .count();
    let g5 = GUARDRAIL_RULES[4]
        .1
        .iter()
        .filter(|term| text.contains(**term))
        .count();
    assert_eq!((g1, g5), (1, 1), "the fixture must still be a tie");
}

/// The canonical payload is Python's `sort_keys`, compact, `ensure_ascii=False`
/// JSON: a non-ASCII title must contribute literal UTF-8 bytes, not `\u` escapes.
#[test]
fn identity_payload_keeps_literal_utf8() {
    let payload = agentmesh_ops_review_guardrail_classifier::identity_payload(&json!({
        "repo": "example-org/demo",
        "title": "スキーマの不一致 — café",
        "comment_id": 4210,
    }));
    assert_eq!(
        payload,
        "{\"comment_id\":4210,\"finding_url\":null,\"path\":null,\"pr_url\":null,\
         \"repo\":\"example-org/demo\",\"summary\":null,\"title\":\"スキーマの不一致 — café\"}"
    );
    assert!(
        !payload.contains("\\u"),
        "ensure_ascii=False keeps literal UTF-8"
    );
    assert!(payload.contains('é'));
}

/// `evidence_id` is a function of the identity fields only, so it must
/// recompute from every record a fixture pins.
#[test]
fn evidence_id_recomputes_from_the_record() {
    let mut checked = 0;
    for case in load_parity_cases(&testdata()).expect("fixtures should load") {
        let Some(record) = case.expected.as_object() else {
            continue;
        };
        let Some(expected) = record.get("evidence_id").and_then(Value::as_str) else {
            continue;
        };
        let actual = agentmesh_ops_review_guardrail_classifier::evidence_id(&case.expected);
        assert_eq!(actual, expected, "{}", case.name);
        checked += 1;
    }
    assert!(
        checked >= 5,
        "expected every evidence fixture, got {checked}"
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        json!(null),
        json!({"op": "normalize_finding_text"}),
        json!({"op": "normalize_finding_text", "values": "text"}),
        json!({"op": "normalize_finding_text", "values": [{"a": 1}]}),
        json!({"op": "normalize_finding_text", "values": [1.5]}),
        json!({"op": "classify_guardrail", "values": [[1]]}),
        json!({"op": "evidence_id"}),
        json!({"op": "evidence_id", "record": "not-an-object"}),
        json!({"op": "build_evidence_record", "observed_at": "x"}),
        json!({"op": "unknown"}),
        json!({}),
    ] {
        let error = handle(request.clone()).expect_err("request should be rejected");
        assert_eq!(
            error.kind,
            agentmesh_ops_kit::ErrorKind::InvalidRequest,
            "{request}"
        );
    }
    assert_eq!(
        handle(json!({"op": "build_evidence_record", "finding": {}})),
        Err(OpsError::invalid_request("missing observed_at"))
    );
}

#[test]
fn stdio_matches_python() {
    for case in load_parity_cases(&testdata()).expect("fixtures should load") {
        let input = std::fs::read(testdata().join(format!("{}.input.json", case.name)))
            .expect("input file");
        let mut child = Command::new(env!(
            "CARGO_BIN_EXE_agentmesh-ops-review-guardrail-classifier"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("binary starts");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(&input)
            .expect("write request");
        let output = child.wait_with_output().expect("binary runs");
        assert_eq!(output.status.code(), Some(0), "{}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("stdout is one JSON document");
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}
