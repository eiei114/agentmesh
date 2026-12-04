//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command, the Python tests this
//! slice reuses and the synthetic cases the Python tests do not reach. The
//! assertions below read the fixtures rather than restating Python's answers, so
//! they keep holding when the case files change.

use std::collections::BTreeSet;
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

fn input(name: &str) -> Value {
    let path = testdata().join(format!("{name}.input.json"));
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn stdio(request: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-backlog-candidate-index"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), agentmesh_ops_backlog_candidate_index::handle)
        .expect("backlog-candidate-index cases should match Python output");
    assert_eq!(count, cases().len());
    assert!(
        count >= 60,
        "expected every state, load and repair case, got {count}"
    );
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
        "[]",
        r#"{"op":"unknown"}"#,
        r#"{"op":"candidate_state"}"#,
        r#"{"op":"candidate_state","issue":[]}"#,
        r#"{"op":"candidate_index_refresh_is_complete","statuses_scanned":"blocked"}"#,
        r#"{"op":"load_candidate_index","cache_exists":true,"payload":{},"now":"2026-08-13T00:00:00+00:00","ttl_minutes":120}"#,
        r#"{"op":"load_candidate_index","cache_exists":true,"payload":null,"now":"nope","ttl_minutes":120}"#,
        r#"{"op":"save_candidate_index","now":"2026-08-13T00:00:00+00:00","issues":["not-an-object"]}"#,
        r#"{"op":"update_candidate_index_after_apply","promoted_issue_ids":[1],"age_boosted_issue_ids":[]}"#,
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

// --- cases reused from test_backlog_candidate_index.py ---------------------

/// `test_refresh_requires_complete_backlog_and_blocked_scan`.
#[test]
fn test_refresh_requires_complete_backlog_and_blocked_scan() {
    assert_eq!(expected("refresh-complete"), json!(true));
    assert_eq!(expected("refresh-early-stop"), json!(false));
    assert_eq!(expected("refresh-missing-status"), json!(false));
    assert_eq!(expected("refresh-empty-reason-is-complete"), json!(true));
    assert_eq!(expected("refresh-no-statuses"), json!(false));
}

/// `test_candidate_states_are_deterministic`.
#[test]
fn test_candidate_states_are_deterministic() {
    assert_eq!(expected("state-age-boosted"), json!("age_boosted"));
    assert_eq!(expected("state-split-required"), json!("split_required"));
    assert_eq!(expected("state-blocked-status"), json!("blocked"));
    assert_eq!(expected("state-ready"), json!("ready"));
    // The same four issues, answered twice, must agree; the parity suite's
    // second read is the binary above, so re-asking the library proves the
    // classifier is a pure function of the issue.
    for name in [
        "state-age-boosted",
        "state-split-required",
        "state-blocked-status",
        "state-ready",
    ] {
        let first = agentmesh_ops_backlog_candidate_index::handle(input(name)).unwrap();
        let second = agentmesh_ops_backlog_candidate_index::handle(input(name)).unwrap();
        assert_eq!(first, second, "{name}");
    }
}

/// `test_cache_round_trip_stale_and_sanitized_fields`.
#[test]
fn test_cache_round_trip_stale_and_sanitized_fields() {
    let saved = expected("save-cache-round-trip");
    assert_eq!(saved["state_counts"], json!({"ready": 1}));
    assert_eq!(
        saved["payload"]["generated_at"],
        json!("2026-08-13T00:00:00+00:00")
    );
    let rows = saved["payload"]["issues"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "the todo issue is not cached");
    assert!(
        rows[0].get("comments").is_none(),
        "extra fields must not be cached"
    );

    let hit = expected("load-cache-hit");
    assert_eq!(hit["status"], json!("hit"));
    assert_eq!(hit["age_seconds"], json!(1800));
    assert_eq!(hit["state_counts"], json!({"ready": 1}));

    let stale = expected("load-cache-stale");
    assert_eq!(stale["status"], json!("stale"));
    assert_eq!(stale["rows"], json!([]));
}

/// `test_apply_update_removes_promoted_and_marks_age_boosted`.
#[test]
fn test_apply_update_removes_promoted_and_marks_age_boosted() {
    let updated = expected("update-removes-promoted-and-marks-age-boosted");
    assert_eq!(updated["changed"], json!(true));
    assert_eq!(updated["state_counts"], json!({"age_boosted": 1}));
    let rows = updated["payload"]["issues"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], json!("2"));
    assert_eq!(rows[0]["metadata"]["age_boosted"], json!(true));
    assert_eq!(rows[0]["candidate_index_state"], json!("age_boosted"));
}

// --- synthetic cases the Python tests do not cover ------------------------

/// A `metadata` value that is not an object reads as empty, like `_metadata`.
#[test]
fn non_object_metadata_reads_as_ready() {
    assert_eq!(expected("state-metadata-not-an-object"), json!("ready"));
    assert_eq!(
        expected("save-age-boosted-and-metadata-not-object")["state_counts"],
        json!({"age_boosted": 1, "ready": 1})
    );
}

/// The blocked marker accepts the full-width colon.
#[test]
fn full_width_colon_marker_blocks() {
    assert_eq!(expected("state-full-width-colon-blocked"), json!("blocked"));
    assert_eq!(
        agentmesh_ops_backlog_candidate_index::handle(input("state-full-width-colon-blocked"))
            .unwrap(),
        json!("blocked")
    );
}

/// A blocked status outranks the age boost, in both orders the metadata allows.
#[test]
fn blocked_wins_over_age_boosted() {
    assert_eq!(expected("state-age-boosted-and-blocked"), json!("blocked"));
    assert_eq!(
        expected("state-age-boosted-with-text-marker"),
        json!("blocked")
    );
    assert_eq!(expected("state-age-boosted"), json!("age_boosted"));
}

/// A `generated_at` in the future clamps the age to `0` and stays a hit.
#[test]
fn future_generated_at_clamps_to_zero() {
    let result = expected("load-future-generated-at");
    assert_eq!(result["status"], json!("hit"));
    assert_eq!(result["age_seconds"], json!(0));
}

/// The repair pass over a cache the flag says is missing reports unchanged.
#[test]
fn missing_cache_update_reports_unchanged() {
    let result = expected("update-missing-cache");
    assert_eq!(result["changed"], json!(false));
    assert_eq!(result["payload"], Value::Null);
    assert_eq!(result["state_counts"], json!({}));
    // The cache text is present in the request and still must not be repaired:
    // the flag, not the text, is the contract.
    assert!(input("update-missing-cache")["payload"].is_string());
}

/// `candidate_index_state` and `state_counts` cover every bucket, including
/// `unknown`, which only the repair pass can produce.
#[test]
fn every_state_bucket_appears() {
    let mut buckets: BTreeSet<String> = BTreeSet::new();
    for case in cases() {
        collect_states(&case.expected, &mut buckets);
    }
    for state in [
        "human_owned",
        "split_required",
        "blocked",
        "age_boosted",
        "ready",
        "unknown",
    ] {
        assert!(buckets.contains(state), "no fixture produces {state}");
    }
}

/// Collect every `candidate_index_state` value and `state_counts` key.
fn collect_states(value: &Value, buckets: &mut BTreeSet<String>) {
    match value {
        Value::String(state) if is_state(state) => {
            buckets.insert(state.clone());
        }
        Value::Object(entries) => {
            for (key, value) in entries {
                if key == "state_counts" {
                    if let Some(counts) = value.as_object() {
                        buckets.extend(counts.keys().cloned());
                    }
                }
                collect_states(value, buckets);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_states(item, buckets);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Whether the string is one of the five states the index stores.
fn is_state(text: &str) -> bool {
    matches!(
        text,
        "human_owned" | "split_required" | "blocked" | "age_boosted" | "ready"
    )
}

/// `ISSUE_FIELDS` is the Python tuple, in order: `compact_issue` relies on it.
#[test]
fn issue_field_order_is_the_python_tuple() {
    assert_eq!(
        expected("index-contract")["issue_fields"],
        json!([
            "id",
            "identifier",
            "status",
            "title",
            "description",
            "priority",
            "project_id",
            "assignee_id",
            "assignee_type",
            "created_at",
            "updated_at",
            "metadata",
        ])
    );
    assert_eq!(
        expected("index-contract")["index_statuses"],
        json!(["backlog", "blocked"])
    );
    assert_eq!(
        expected("index-contract")["default_index_ttl_minutes"],
        json!(120)
    );
}

/// Every operation the crate answers has at least one fixture.
#[test]
fn fixtures_cover_every_operation() {
    let operations: BTreeSet<String> = cases()
        .iter()
        .filter_map(|case| case.input["op"].as_str().map(str::to_owned))
        .collect();
    for op in [
        "index_contract",
        "candidate_state",
        "compact_issue",
        "candidate_index_refresh_is_complete",
        "load_candidate_index",
        "save_candidate_index",
        "update_candidate_index_after_apply",
    ] {
        assert!(operations.contains(op), "no {op} fixture");
    }
}
