use std::path::Path;

use agentmesh_ops_okf_artifact_contract::handle;
use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("okf-artifact-contract cases should match Python output");
    assert!(count >= 120, "expected the full fixture set, found {count}");
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = cases();
    for op in [
        "sha256_bytes",
        "normalize_path",
        "canonical_graph_payload",
        "normalized_graph_hash",
        "validate_graph",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_cover_every_error_code_and_message() {
    let cases = cases();
    let messages: Vec<&str> = cases
        .iter()
        .filter_map(|case| case.expected.pointer("/error/message"))
        .filter_map(Value::as_str)
        .collect();
    for needle in [
        "unsupported_schema: unsupported graph schema: ",
        "invalid_graph: nodes, edges, and warnings must be arrays",
        "invalid_graph: graph counts differ from payload",
        "stale_graph: graph contains source warnings",
        "graph_hash_mismatch: normalized graph hash differs",
        "invalid_graph: node required fields are missing",
        "invalid_graph: duplicate node id: ",
        "invalid_graph: v2 node lacks namespace/sensitivity: ",
        "stale_graph: source hash differs: ",
        "path_escape: path escapes vault root: ",
        "path_escape: absolute path escapes vault root: ",
        "invalid_file: path is not a regular file: ",
        "invalid_graph: edge required fields are missing",
        "invalid_graph: edge points to unknown node: ",
        "unsafe_graph: candidate Decision Record cannot create served edge: ",
        "unsafe_graph: candidate edge cannot be served: ",
    ] {
        assert!(
            messages.iter().any(|message| message.starts_with(needle)),
            "no fixture for {needle}"
        );
    }
    for case in &cases {
        if let Some(kind) = case.expected.pointer("/error/kind") {
            assert_eq!(kind, "failed", "{}", case.name);
        }
    }
}

#[test]
fn fixtures_pin_the_validation_order_and_the_canonical_hash() {
    let cases = cases();
    let by_name = |name: &str| {
        cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("missing fixture {name}"))
    };
    // Same graph, different node/edge order, one hash.
    assert_eq!(
        by_name("hash-input-order-a").expected,
        by_name("hash-input-order-b").expected
    );
    assert_eq!(
        by_name("hash-ignores-generated-at").expected,
        by_name("hash-ignores-generated-at-other-value").expected
    );
    assert_ne!(
        by_name("hash-input-order-a").expected,
        by_name("hash-node-field-changed").expected
    );
    // The first failing check wins.
    for (name, prefix) in [
        ("validate-order-schema-before-counts", "unsupported_schema"),
        (
            "validate-order-counts-before-hash",
            "invalid_graph: graph counts",
        ),
        ("validate-warnings-before-hash", "stale_graph"),
        (
            "validate-order-first-stale-before-second-invalid",
            "stale_graph",
        ),
        (
            "validate-order-node-error-before-edge-error",
            "invalid_graph: node required",
        ),
        (
            "validate-decision-candidate-before-candidate-edge",
            "unsafe_graph: candidate Decision",
        ),
        (
            "validate-edge-unknown-node-before-candidate",
            "invalid_graph: edge points",
        ),
    ] {
        let message = by_name(name).expected["error"]["message"]
            .as_str()
            .unwrap_or_default();
        assert!(message.starts_with(prefix), "{name}: {message}");
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let graph = json!({ "schema_version": "okf-derived-graph.v2" });
    for request in [
        Value::Null,
        json!([]),
        json!({ "text": "x" }),
        json!({ "op": 5 }),
        json!({ "op": "unknown" }),
        json!({ "op": "sha256_bytes" }),
        json!({ "op": "sha256_bytes", "text": 5 }),
        json!({ "op": "normalize_path", "path": null }),
        json!({ "op": "canonical_graph_payload" }),
        json!({ "op": "canonical_graph_payload", "graph": [] }),
        json!({ "op": "normalized_graph_hash", "graph": "x" }),
        json!({ "op": "validate_graph" }),
        json!({ "op": "validate_graph", "graph": graph, "require_v2": "yes" }),
        json!({ "op": "validate_graph", "graph": graph, "require_v2": 1 }),
        json!({ "op": "validate_graph", "graph": graph, "source_files": [] }),
        json!({ "op": "validate_graph", "graph": graph, "source_files": { "a.md": 5 } }),
        // Python would raise a non-contract exception here.
        json!({ "op": "canonical_graph_payload", "graph": { "nodes": ["x"] } }),
        json!({ "op": "canonical_graph_payload", "graph": { "nodes": {} } }),
        json!({ "op": "canonical_graph_payload", "graph": { "edges": [1] } }),
        json!({ "op": "canonical_graph_payload", "graph": { "nodes": [{ "id": [1] }] } }),
        json!({ "op": "validate_graph", "graph": { "schema_version": ["okf-derived-graph.v2"] } }),
        json!({ "op": "validate_graph", "graph": {
            "schema_version": "okf-derived-graph.v2", "nodes": ["x"], "edges": [], "warnings": [],
            "node_count": 1, "edge_count": 0, "warning_count": 0 } }),
    ] {
        let error = handle(request.clone()).expect_err(&format!("should reject {request}"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

#[test]
fn contract_failures_are_failed_documents_with_code_and_message() {
    let error = handle(json!({
        "op": "validate_graph",
        "graph": { "schema_version": "okf-derived-graph.v1" }
    }))
    .expect_err("v1 is refused by default");
    assert_eq!(error.kind.as_str(), "failed");
    assert_eq!(
        error.message,
        "unsupported_schema: unsupported graph schema: 'okf-derived-graph.v1'"
    );
}
