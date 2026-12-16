use std::path::Path;

use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count =
        agentmesh_ops_kit::check_parity(&testdata, agentmesh_ops_instruction_compaction::handle)
            .expect("instruction-compaction cases should match Python output");
    assert!(count >= 50, "expected the full fixture set, got {count}");
}

fn error_of(case: &agentmesh_ops_kit::ParityCase) -> Option<&str> {
    (case.expected["ok"] == false).then(|| {
        assert_eq!(case.expected["error_code"], "compaction");
        case.expected["error"].as_str().expect("error message")
    })
}

#[test]
fn every_compaction_error_message_has_a_python_fixture() {
    let cases = cases();
    let errors: Vec<&str> = cases.iter().filter_map(error_of).collect();
    for fragment in [
        "found 'Operational note:' without boundary 'Multica spine rule:'",
        "found 'PR Link Binding Rule:' without boundary 'Work-agent git safety rule:'",
        "old productive progress marker is missing",
        "old productive progress block changed; refusing lossy replacement",
        "golden output hash mismatch: agent-a",
        "required markers missing from policy: agent-a",
        "domain invariant missing for agent-a: Missing rule:",
        "domain invariant missing for agent-a: Second missing:",
        "--agent-id and --exclude-agent-id are mutually exclusive",
        "agent id is not in compaction policy: agent-a",
        "agent id is not in compaction policy: zzz",
        "agent id is not in compaction policy: alpha",
        "target filter selected no agents",
    ] {
        assert!(
            errors.iter().any(|error| *error == fragment || {
                // The unknown-id fixtures use different ids; match the prefix.
                fragment.starts_with("agent id is not in compaction policy:")
                    && error.starts_with("agent id is not in compaction policy:")
            }),
            "no fixture for error: {fragment}"
        );
    }
    // The retired-block residual check is unreachable through the Python
    // control flow; the other error shapes are all fixtured above.
}

#[test]
fn hash_gate_has_accepted_and_mutated_block_fixtures() {
    let cases = cases();
    let gate: Vec<_> = cases
        .iter()
        .filter(|case| case.input["op"] == "replace_productive_block")
        .collect();
    assert!(gate.iter().any(|case| case.expected.is_string()));
    assert!(gate.iter().any(|case| case.expected["error"]
        == "old productive progress block changed; refusing lossy replacement"));
}

#[test]
fn compaction_is_fixtured_for_v2_retired_and_crlf_documents() {
    let cases = cases();
    let compact: Vec<_> = cases
        .iter()
        .filter(|case| case.input["op"] == "compact_instructions")
        .collect();
    let already_v2 = compact
        .iter()
        .find(|case| {
            case.input["source"].as_str().is_some_and(|s| {
                s.contains("PRODUCTIVE PROGRESS CONTRACT v2") && !s.contains("MANDATORY")
            })
        })
        .expect("already-v2 fixture");
    assert!(already_v2.expected.is_string());
    let crlf = compact
        .iter()
        .find(|case| {
            case.input["source"]
                .as_str()
                .is_some_and(|s| s.contains("\r\n") && s.contains("MANDATORY PRODUCTIVE"))
        })
        .expect("CRLF fixture");
    let text = crlf.expected.as_str().expect("compacted text");
    assert!(!text.contains('\r'));
    assert!(text.contains("PR DELIVERY CONTRACT v2"));
    assert!(compact.iter().any(|case| {
        case.expected.as_str().is_some_and(|text| {
            text.contains("MEDIA ATTACHMENT IDEMPOTENCY RULE")
                && !text.contains("Operational note:")
        })
    }));
}

#[test]
fn target_selection_is_fixtured_for_every_filter() {
    let cases = cases();
    let select: Vec<_> = cases
        .iter()
        .filter(|case| case.input["op"] == "select_targets")
        .collect();
    let selected = |include: bool, exclude: bool| {
        select.iter().any(|case| {
            let has = |key: &str| {
                case.input[key]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())
            };
            has("include_ids") == include
                && has("exclude_ids") == exclude
                && case.expected.is_array()
        })
    };
    assert!(selected(true, false), "no include-only fixture");
    assert!(selected(false, true), "no exclude-only fixture");
    assert!(selected(false, false), "no unfiltered fixture");
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!({ "text": "x" }),
        json!({ "op": "unknown" }),
        json!({ "op": "sha256_text" }),
        json!({ "op": "normalize", "text": 3 }),
        json!({ "op": "replace_between", "text": "a" }),
        json!({ "op": "compact_instructions", "source": "a" }),
        json!({ "op": "validate_compacted_output", "target": [], "compacted": "", "agent_id": "a" }),
        json!({ "op": "select_targets", "targets": "x" }),
        json!({ "op": "select_targets", "targets": [1] }),
        json!({ "op": "select_targets", "targets": [], "include_ids": [1] }),
        json!({ "op": "select_targets", "targets": [{ "agent_id": 3 }] }),
    ] {
        let error = agentmesh_ops_instruction_compaction::handle(request)
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}

#[test]
fn drift_in_constants_or_hash_is_caught() {
    use agentmesh_ops_instruction_compaction as c;
    assert_eq!(
        c::OLD_PRODUCTIVE_MARKER,
        "MANDATORY PRODUCTIVE PROGRESS CONTRACT v1"
    );
    assert_eq!(c::NEW_PRODUCTIVE_MARKER, "PRODUCTIVE PROGRESS CONTRACT v2");
    assert_eq!(
        c::OLD_PRODUCTIVE_SHA256,
        "572d2f49c3de9fcd26c0e0a4107bc8a7160b1d2a855cbcc172366ee2e1259f3f"
    );
    assert_eq!(
        c::sha256_text("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
