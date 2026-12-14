use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_rank_free_models::handle;
use serde_json::{json, Map, Value};

const GATES: [&str; 5] = [
    "free",
    "available",
    "not_deprecated",
    "tool_metadata",
    "not_exhausted",
];
const LEGACY_GATES: [&str; 5] = ["free", "available", "not_deprecated", "smoke", "tools"];

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    let cases = check_parity(&testdata(), handle).expect("Python parity");
    assert!(cases >= 30, "only {cases} parity cases");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-rank-free-models"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stdio binary");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdio_returns_only_the_python_result_document() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let out = stdio(&case.input.to_string());
        assert!(out.status.success(), "{}: {out:?}", case.name);
        assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        r#"{"operation":"unsupported"}"#,
        r#"{"operation":"score"}"#,
        r#"{"operation":"score","row":[]}"#,
        r#"{"operation":"evaluate","model":"m","meta":{},"zero_cost":true}"#,
        r#"{"operation":"evaluate","model":"m","available":[],"exhausted":[],"zero_cost":true}"#,
        r#"{"operation":"evaluate","model":"m","meta":{},"available":[],"exhausted":[],"zero_cost":1}"#,
        r#"{"operation":"task_models","task":[]}"#,
        r#"{"operation":"task_models","task":{"usage":[{"model":5}]}}"#,
        r#"{"operation":"render_summary","data":[]}"#,
        r#"{"operation":"render_summary","data":{}}"#,
    ] {
        let out = stdio(input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
    }
}

#[test]
fn every_operation_has_a_fixture() {
    let mut operations = BTreeSet::new();
    for case in load_parity_cases(&testdata()).unwrap() {
        if let Some(operation) = case.input["operation"].as_str() {
            operations.insert(operation.to_owned());
        }
    }
    for operation in ["score", "evaluate", "task_models", "render_summary"] {
        assert!(operations.contains(operation), "no fixture for {operation}");
    }
}

fn gate_row(gates: [&str; 5], values: &[bool], method: Option<&str>) -> Value {
    let mut map = Map::new();
    for (gate, value) in gates.iter().zip(values) {
        map.insert((*gate).to_owned(), json!(value));
    }
    let mut row = json!({ "gates": map });
    if let Some(method) = method {
        row["ranking_method"] = json!(method);
    }
    row
}

#[test]
fn passing_agrees_with_the_free_model_slot_port() {
    for method in [
        Some("external-benchmarks-v2"),
        Some("external-benchmarks-v1"),
        None,
    ] {
        for mask in 0_u8..32 {
            let values: Vec<bool> = (0..5).map(|index| mask & (1 << index) != 0).collect();
            for gates in [GATES, LEGACY_GATES] {
                let mut row = gate_row(gates, &values, method);
                assert_eq!(
                    agentmesh_ops_rank_free_models::passing(&row),
                    agentmesh_ops_free_model_slot::passing(&row),
                    "{row}"
                );
                row["evals"] = json!([{"passed": true}, {"passed": mask % 2 == 0}]);
                assert_eq!(
                    agentmesh_ops_rank_free_models::passing(&row),
                    agentmesh_ops_free_model_slot::passing(&row),
                    "{row}"
                );
            }
        }
    }
}
