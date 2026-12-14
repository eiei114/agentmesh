//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python
//! tests this slice reuses, plus the ledger, dry-run and event-kind cases that
//! belong to the separate `agentmesh_ledger.py` slice.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("fixtures should load")
}

fn expected(name: &str) -> Value {
    let path = testdata().join(format!("{name}.expected.json"));
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-shadow-precedence"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), agentmesh_ops_shadow_precedence::handle)
        .expect("shadow-precedence cases should match Python output");
    assert_eq!(count, cases().len());
    assert!(count >= 30, "expected the classifier and resolver cases");
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert!(output.status.success(), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_a_malformed_request_with_exit_two() {
    for text in [
        "not json",
        r#"{"op":"classify_shadow_outcome","python_ok":true,"python_compact":{},"shadow":{"ok":true,"compact":{}},"compare":{"ok":false,"mismatch_count":"three"}}"#,
        r#"{"op":"unknown"}"#,
        r#"{"op":"resolve_apply_candidate_set","payload":[]}"#,
    ] {
        let output = stdio(text.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{text}: {output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{text}"
        );
    }
}

/// The invariant the whole dual-run design rests on: no input may produce a
/// decision that allows both candidate sets. It has its own fixture, and every
/// fixture of both operations is checked.
#[test]
fn apply_both_forbidden_is_always_true() {
    let dedicated = expected("apply-both-forbidden-always-true");
    assert_eq!(dedicated["apply_both_forbidden"], json!(true));
    assert_eq!(
        dedicated["apply_authority"],
        json!("agentmesh"),
        "the dedicated case must be the one branch that allows an AgentMesh apply"
    );
    assert_eq!(dedicated["allow_apply"], json!(true));

    for case in cases() {
        assert_eq!(
            case.expected["apply_both_forbidden"],
            json!(true),
            "{}",
            case.name
        );
    }
}

#[test]
fn fixtures_cover_both_operations_and_every_event_kind() {
    let cases = cases();
    let of_op = |op: &str| -> Vec<&ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };

    let classify = of_op("classify_shadow_outcome");
    assert!(classify.len() >= 15, "no classifier fixtures");
    for event_kind in [
        "agentmesh_shadow_match",
        "agentmesh_shadow_mismatch",
        "agentmesh_snapshot_identity_mismatch",
        "agentmesh_selector_failed",
        "agentmesh_artifact_invalid",
        "agentmesh_shadow_skipped",
        "agentmesh_python_selector_failed",
        "agentmesh_canary_mismatch_fallback",
        "agentmesh_fallback_taken",
    ] {
        assert!(
            classify
                .iter()
                .any(|case| case.expected["event_kind"] == event_kind),
            "no classifier fixture for {event_kind}"
        );
    }
    for authority in ["python", "none", "agentmesh"] {
        assert!(
            classify
                .iter()
                .any(|case| case.expected["apply_authority"] == authority),
            "no classifier fixture with apply_authority={authority}"
        );
    }

    let resolve = of_op("resolve_apply_candidate_set");
    assert!(resolve.len() >= 10, "no resolver fixtures");
    for source in ["python", "python_fallback", "agentmesh", "none"] {
        assert!(
            resolve
                .iter()
                .any(|case| case.expected["selection_source"] == source),
            "no resolver fixture with selection_source={source}"
        );
    }
    for reason in [
        "forbid_apply",
        "double_apply_forbidden",
        "ignored_agentmesh_candidates_under_python_authority",
    ] {
        assert!(
            resolve
                .iter()
                .any(|case| case.expected["blocked_reason"] == reason),
            "no resolver fixture with blocked_reason={reason}"
        );
    }
    assert!(
        resolve.iter().any(|case| case.expected["blocked_reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("agentmesh_blocked:"))),
        "no resolver fixture for a blocker fallback"
    );
    assert!(
        resolve
            .iter()
            .any(|case| case.expected["discarded_agentmesh_count"] == json!(0)),
        "no resolver fixture that keeps the AgentMesh count"
    );
}

/// Port of the classifier assertions from the Python test file, as named in
/// `testdata/README.md`.
#[test]
fn classifier_decisions_match_the_python_tests() {
    let case = expected("match-keeps-python-apply");
    assert_eq!(case["failure_code"], json!(null));
    assert_eq!(case["event_kind"], json!("agentmesh_shadow_match"));
    assert_eq!(case["apply_authority"], json!("python"));
    assert_eq!(case["allow_apply"], json!(true));

    let case = expected("mismatch-falls-back-to-python");
    assert_eq!(case["failure_code"], json!("shadow_mismatch"));
    assert_eq!(case["apply_authority"], json!("python"));
    assert_eq!(case["selection_source"], json!("python"));
    assert_eq!(case["allow_apply"], json!(true));
    assert_eq!(case["fallback_taken"], json!(true));

    let case = expected("snapshot-identity-skips-compare");
    assert_eq!(case["failure_code"], json!("snapshot_identity_mismatch"));
    assert_eq!(case["compare_skipped"], json!(true));
    assert_eq!(case["apply_authority"], json!("python"));

    let case = expected("selector-failure-nonblocking-for-python");
    assert_eq!(case["failure_code"], json!("agentmesh_selector_failed"));
    assert_eq!(case["allow_apply"], json!(true));
    assert_eq!(case["apply_authority"], json!("python"));

    let case = expected("canary-mismatch-python-fallback");
    assert_eq!(case["failure_code"], json!("shadow_mismatch"));
    assert_eq!(case["apply_authority"], json!("python"));
    assert_eq!(
        case["event_kind"],
        json!("agentmesh_canary_mismatch_fallback")
    );
    assert_eq!(case["fallback_taken"], json!(true));

    let case = expected("canary-exact-match-agentmesh-authority");
    assert_eq!(case["failure_code"], json!(null));
    assert_eq!(case["apply_authority"], json!("agentmesh"));
    assert_eq!(case["selection_source"], json!("agentmesh"));
}

/// Port of the resolver assertions from the Python test file.
#[test]
fn resolver_decisions_match_the_python_tests() {
    let case = expected("python-authority-ignores-agentmesh-set");
    assert_eq!(
        case["promotion_candidates"],
        json!([{
            "issue_key": "AM-201",
            "issue_id": "iss-am201",
            "promotion_metadata_complete": false,
            "apply_metadata": {"set_keys": {}, "remove_keys": []},
        }])
    );
    assert_eq!(case["selection_source"], json!("python"));
    assert_eq!(case["discarded_agentmesh_count"], json!(1));
    assert_eq!(case["age_boost_actions"][0]["issue_key"], json!("AM-050"));

    let case = expected("dual-apply-marker-blocks-all");
    assert_eq!(case["promotion_candidates"], json!([]));
    assert_eq!(case["selection_source"], json!("none"));
    assert_eq!(case["blocked_reason"], json!("double_apply_forbidden"));
}

/// The branches the Python tests do not reach, but the code does.
#[test]
fn synthetic_cases_cover_unreachable_python_branches() {
    // An unknown authority mode loads as `python`.
    let case = expected("unknown-authority-mode-coerced-to-python");
    assert_eq!(case["authority_mode"], json!("python"));
    assert_eq!(case["apply_authority"], json!("python"));

    // An artefact needle in the shadow error is an artefact failure; other text
    // is a selector failure.
    let case = expected("shadow-error-artifact-needle");
    assert_eq!(case["failure_code"], json!("agentmesh_artifact_invalid"));
    assert_eq!(case["event_kind"], json!("agentmesh_artifact_invalid"));
    let case = expected("shadow-error-not-artifact-needle");
    assert_eq!(case["failure_code"], json!("agentmesh_selector_failed"));

    // An empty compare is present but not ok; an absent one was never taken.
    let case = expected("compare-empty-object");
    assert_eq!(case["failure_code"], json!("shadow_mismatch"));
    assert_eq!(case["detail_code"], json!("mismatch_count=0"));
    let case = expected("compare-absent");
    assert_eq!(case["detail_code"], json!("compare_missing"));
    assert_eq!(case["compare_skipped"], json!(true));

    // `apply_authority: agentmesh` is not honoured while the mode is python.
    let case = expected("agentmesh-apply-authority-under-python-mode");
    assert_eq!(case["selection_source"], json!("python"));
    assert_eq!(
        case["blocked_reason"],
        json!("ignored_agentmesh_candidates_under_python_authority")
    );
    assert_eq!(case["discarded_agentmesh_count"], json!(1));
}

/// `detail_code` is `(err[:80] or "shadow_failed").replace("\n", " ")`.
#[test]
fn detail_code_truncates_to_eighty_characters() {
    let case = expected("detail-code-truncated-at-80");
    let detail = case["detail_code"].as_str().unwrap();
    assert_eq!(detail.chars().count(), 80);
    assert_eq!(detail, format!("abcde {}", "f".repeat(74)));

    let case = expected("shadow-error-empty-detail");
    assert_eq!(case["detail_code"], json!("shadow_failed"));
}
