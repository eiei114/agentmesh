use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases =
        agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_operator_note_common::handle)
            .expect("operator-note-common cases should match Python output");
    assert!(cases >= 90, "expected the full fixture set, got {cases}");
}

fn expected_of(name: &str) -> Value {
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    cases
        .into_iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("missing fixture {name}"))
        .expected
}

#[test]
fn fixtures_pin_the_visibility_reasons_and_refusal() {
    for (name, reason) in [
        (
            "visible-blocked-for-assigned-issue",
            "assigned_issue_visible_comment_would_retrigger",
        ),
        ("visible-allowed-after-unassign-first", "unassign_first"),
        ("visible-allowed-without-assignee", "no_assignee"),
    ] {
        assert_eq!(expected_of(name)["reason"], reason, "{name}");
    }
    assert_eq!(
        expected_of("visible-blocked-for-assigned-issue")["allowed"],
        false
    );
    assert_eq!(
        expected_of("apply-visible-comment-refused-for-assigned")["error"]["message"],
        "visible operator note refused: assigned issues retrigger comment-triggered runs; use metadata-only mode or pass --unassign-first / safe-operator-stop.py"
    );
    assert_eq!(
        expected_of("apply-invalid-kind-4")["error"]["message"],
        "unsupported operator note kind: warn"
    );
}

#[test]
fn fixtures_pin_marker_and_metadata_prefix() {
    let comment = expected_of("format-marks-non-triggering");
    let comment = comment["comment"].as_str().expect("comment text");
    assert!(comment.starts_with("Operator note (non-triggering): `diagnosis`\n"));
    assert!(comment.ends_with("must not re-trigger the previous assignee.\n"));

    let metadata = expected_of("metadata-extra-in-order");
    let keys: Vec<&str> = metadata["metadata"]
        .as_array()
        .expect("metadata list")
        .iter()
        .map(|pair| pair[0].as_str().expect("key"))
        .collect();
    assert_eq!(
        keys,
        [
            "operator_note_last_at",
            "operator_note_kind",
            "operator_note_body",
            "operator_note_source",
            "zeta",
            "alpha",
            "operator_note_previous_assignee",
        ]
    );
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    for op in [
        "issue_has_assignee",
        "visible_comment_allowed",
        "format_operator_note_visible_comment",
        "record_operator_note_metadata",
        "cancel_non_terminal_runs",
        "apply_operator_note",
        "plan_operator_note",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
    for kind in ["stop", "split", "diagnosis", "note"] {
        assert!(
            cases.iter().any(|case| case.input["kind"] == kind
                && case.input["op"] == "apply_operator_note"
                && case.expected["kind"] == kind),
            "no apply fixture for kind {kind}"
        );
    }
    for status in ["running", "in_progress", "queued"] {
        assert!(
            cases.iter().any(|case| {
                case.input["op"] == "cancel_non_terminal_runs"
                    && case.input["runs"]
                        .as_array()
                        .is_some_and(|runs| runs.iter().any(|run| run["status"] == status))
            }),
            "no run fixture for {status}"
        );
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "issue": {} }),
        json!({ "op": 3 }),
        json!({ "op": "unknown" }),
        json!({ "op": "issue_has_assignee" }),
        json!({ "op": "issue_has_assignee", "issue": [] }),
        json!({ "op": "visible_comment_allowed", "issue": {} }),
        json!({ "op": "visible_comment_allowed", "issue": {}, "unassign_first": "no" }),
        json!({ "op": "format_operator_note_visible_comment", "kind": "note" }),
        json!({ "op": "format_operator_note_visible_comment", "kind": "note", "body": "b", "source": "s", "generated_at": "t", "extra_lines": [1] }),
        json!({ "op": "record_operator_note_metadata", "kind": "note", "body": "b", "source": "s", "generated_at": "t", "extra_metadata": [["k"]] }),
        json!({ "op": "record_operator_note_metadata", "kind": "note", "body": "b", "source": "s", "generated_at": "t", "extra_metadata": {"k": "v"} }),
        json!({ "op": "apply_operator_note", "issue": {}, "kind": "note", "body": "b", "source": "s", "generated_at": "t", "visible_comment": "yes", "unassign_first": false }),
    ] {
        let error = agentmesh_ops_operator_note_common::handle(request.clone())
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
