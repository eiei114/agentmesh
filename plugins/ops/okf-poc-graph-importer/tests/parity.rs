use std::collections::BTreeSet;
use std::path::Path;

use agentmesh_ops_okf_poc_graph_importer::handle;
use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

fn by_name<'a>(
    cases: &'a [agentmesh_ops_kit::ParityCase],
    name: &str,
) -> &'a agentmesh_ops_kit::ParityCase {
    cases
        .iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("missing fixture {name}"))
}

/// Every string value stored under `key`, anywhere in `value`.
fn collect(value: &Value, key: &str, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (name, child) in map {
                if name == key {
                    if let Some(text) = child.as_str() {
                        out.insert(text.to_owned());
                    }
                }
                collect(child, key, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect(item, key, out)),
        _ => {}
    }
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("okf-poc-graph-importer cases should match Python output");
    assert!(count >= 430, "expected the full fixture set, found {count}");
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = cases();
    for op in [
        "graph_payload",
        "sha256_bytes",
        "yaml_unquote",
        "split_frontmatter",
        "parse_frontmatter_block",
        "resolve_bundle_link",
        "normalize_bundle_rel",
        "extract_index_concept_paths",
        "node_from_concept",
        "verify_source_hashes",
        "relation_from_context",
        "node_serves_default",
        "metadata_values",
        "resolve_metadata_target",
        "edge_id_for",
        "make_edge",
        "extract_frontmatter_link_edges",
        "extract_markdown_link_edges",
        "extract_index_edges",
        "dedupe_edges",
        "validate_edge_safety",
        "bundle_hash",
        "normalize_generated_at_for_hash",
        "normalized_payload_hash",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_cover_every_error_message() {
    let cases = cases();
    let messages: Vec<&str> = cases
        .iter()
        .filter_map(|case| case.expected.pointer("/error/message"))
        .filter_map(Value::as_str)
        .collect();
    for needle in [
        "concept file has no frontmatter: ",
        "malformed concept frontmatter: ",
        "OKF bundle index.md not found: index.md",
        "OKF index.md did not contain any concept markdown links",
        "concept file missing required frontmatter fields ['okf_id', 'type', 'title', 'source_path', 'source_hash']: ",
        "concept file missing required frontmatter fields ['title', 'source_path', 'source_hash']: ",
        "concept file missing required frontmatter fields ['okf_id']: ",
        "concept file missing required frontmatter fields ['type']: ",
        "concept file missing required frontmatter fields ['title']: ",
        "concept file missing required frontmatter fields ['source_path']: ",
        "concept file missing required frontmatter fields ['source_hash']: ",
        "invalid Decision Record metadata in ",
        "candidate edge cannot be accepted: ",
        "explicit edge must be accepted in this deterministic graph: ",
        "edge is missing provenance: ",
        "v2 graph output requires --namespace and --sensitivity",
        "unsupported graph schema selector: v3",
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
fn fixtures_cover_every_warning_code_and_relation() {
    let cases = cases();
    let mut codes = BTreeSet::new();
    let mut relations = BTreeSet::new();
    for case in &cases {
        collect(&case.expected, "code", &mut codes);
        collect(&case.expected, "relation_type", &mut relations);
    }
    for code in [
        "missing_index_target",
        "missing_index_edge_target",
        "missing_source",
        "stale_source_hash",
        "missing_frontmatter_link_target",
        "missing_supersedes_target",
        "missing_markdown_link_target",
    ] {
        assert!(codes.contains(code), "no fixture warning {code}");
    }
    for relation in [
        "references",
        "derived_from",
        "documents",
        "depends_on",
        "blocked_by",
        "unblocks",
        "supersedes",
        "verifies",
        "produced_by",
    ] {
        assert!(relations.contains(relation), "no fixture edge {relation}");
    }
}

#[test]
fn fixtures_pin_the_hashes_and_the_graph_shape() {
    let cases = cases();
    let hash = |name: &str| {
        by_name(&cases, name).expected["normalized_graph_hash"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    // v1 normalizes every `generated_at` key, so the run time never changes
    // the hash. v2 goes through the artifact contract, which drops only the
    // top-level `generated_at`: the one on each edge still changes the hash.
    assert_eq!(
        hash("graph-v1-index-links-and-provenance"),
        hash("graph-v1-generated-at-changes-hash-input-a")
    );
    assert_ne!(
        hash("graph-v2-namespace-and-serving-contract"),
        hash("graph-v2-edge-generated-at-changes-hash")
    );
    assert_ne!(
        hash("graph-v2-namespace-and-serving-contract"),
        hash("graph-v2-different-namespace-changes-hash")
    );
    assert_ne!(
        hash("graph-v1-index-links-and-provenance"),
        hash("graph-v2-namespace-and-serving-contract")
    );
    assert_eq!(
        by_name(&cases, "payload-hash-generated-at-ignored-a").expected,
        by_name(&cases, "payload-hash-generated-at-ignored-b").expected
    );
    assert_ne!(
        by_name(&cases, "bundle-hash-single").expected,
        by_name(&cases, "bundle-hash-crlf-bytes-hashed-raw").expected
    );
    // Insertion order of the file map does not matter; path components do.
    assert_eq!(
        by_name(&cases, "bundle-hash-several-files").expected,
        by_name(&cases, "bundle-hash-insertion-order-ignored").expected
    );
    // v2 adds the serving contract, v1 does not.
    let v2 = &by_name(&cases, "graph-v2-namespace-and-serving-contract").expected;
    assert_eq!(v2["schema_version"], "okf-derived-graph.v2");
    assert_eq!(v2["serving_valid"], true);
    assert!(v2["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .all(|node| node["namespace"] == "project:demo" && node["sensitivity"] == "internal"));
    let stale = &by_name(&cases, "graph-v2-serving-invalid-with-warnings").expected;
    assert_eq!(stale["serving_valid"], false);
    let v1 = &by_name(&cases, "graph-v1-index-links-and-provenance").expected;
    assert_eq!(v1["schema_version"], "okf-derived-graph.v1");
    assert!(v1.get("serving_valid").is_none());
    // Nodes sorted by id (the index node sorts among them), edges by id.
    let ids: Vec<&str> = v1["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert_eq!(ids, ["issue--a", "issue--b", "source--okf-bundle-index"]);
    let edge_ids: Vec<&str> = v1["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .filter_map(|edge| edge["edge_id"].as_str())
        .collect();
    let mut sorted = edge_ids.clone();
    sorted.sort_unstable();
    assert_eq!(edge_ids, sorted);
    for edge in v1["edges"].as_array().expect("edges") {
        assert!(edge["confidence"].is_f64(), "confidence must stay a float");
        assert_eq!(edge["origin"], "explicit");
        assert_eq!(edge["review_status"], "accepted");
    }
    // Duplicate edges collapse.
    let dedup = &by_name(&cases, "graph-repeated-index-link-dedupes-edges").expected;
    assert_eq!(dedup["edge_count"], 3);
}

#[test]
fn fixtures_pin_candidate_decisions_and_warning_order() {
    let cases = cases();
    let candidate = &by_name(&cases, "graph-candidate-decision-is-not-served").expected;
    let relations: Vec<&Value> = candidate["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .filter(|edge| edge["source_path"] != "index.md")
        .map(|edge| &edge["from_id"])
        .collect();
    assert!(
        relations.iter().all(|from| *from == "decision--adopted"),
        "a candidate Decision must not emit edges: {relations:?}"
    );
    let warnings = by_name(&cases, "graph-warning-sort-order-across-codes").expected["warnings"]
        .as_array()
        .expect("warnings")
        .clone();
    let keys: Vec<(String, String, String, String)> = warnings
        .iter()
        .map(|warning| {
            let text = |key: &str| warning[key].as_str().unwrap_or_default().to_owned();
            (
                text("code"),
                text("source_path"),
                text("bundle_path"),
                text("message"),
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert!(keys.len() >= 6, "{keys:?}");
}

#[test]
fn sha256_op_matches_known_digest() {
    assert_eq!(
        handle(json!({ "op": "sha256_bytes", "text": "" })).expect("hash"),
        json!("sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    );
    assert_eq!(
        handle(json!({ "op": "sha256_bytes", "text": "abc" })).expect("hash"),
        json!("sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "text": "x" }),
        json!({ "op": 5 }),
        json!({ "op": "unknown" }),
        json!({ "op": "yaml_unquote" }),
        json!({ "op": "yaml_unquote", "value": 5 }),
        json!({ "op": "split_frontmatter", "text": "x" }),
        json!({ "op": "resolve_bundle_link", "from_rel": "a.md" }),
        json!({ "op": "metadata_values" }),
        json!({ "op": "node_serves_default", "node": "x" }),
        json!({ "op": "relation_from_context", "context": 5 }),
        json!({ "op": "relation_from_context", "context": "x", "fallback": 5 }),
        json!({ "op": "bundle_hash", "bundle_files": [] }),
        json!({ "op": "bundle_hash", "bundle_files": { "a.md": 5 } }),
        json!({ "op": "normalized_payload_hash", "payload": [] }),
        json!({ "op": "graph_payload", "bundle_files": {}, "source_files": {}, "bundle_path": "b" }),
        json!({ "op": "graph_payload", "bundle_files": {}, "source_files": {},
                "generated_at": "t", "bundle_path": "b", "graph_schema": 2 }),
        json!({ "op": "graph_payload", "bundle_files": {}, "source_files": {},
                "generated_at": "t", "bundle_path": "b", "namespace": 5 }),
        json!({ "op": "validate_edge_safety", "edges": [5] }),
        json!({ "op": "validate_edge_safety", "edges": [{ "edge_id": "e" }] }),
        json!({ "op": "dedupe_edges", "edges": {} }),
        json!({ "op": "verify_source_hashes", "source_files": {}, "nodes": [{ "id": "a" }] }),
        // A concept file that the index names but the request does not supply.
        json!({ "op": "node_from_concept", "bundle_files": {}, "bundle_rel": "types/a.md" }),
        json!({ "op": "extract_index_edges", "bundle_files": {}, "nodes": [], "generated_at": "t" }),
    ] {
        let error = handle(request.clone()).expect_err(&format!("should reject {request}"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
    // A concept that does not parse is the Python `ImportError`, not a bad request.
    let error = handle(json!({
        "op": "graph_payload", "bundle_files": { "index.md": "[a](a.md)\n", "a.md": "---\nokf_id: x\n" },
        "source_files": {}, "generated_at": "t", "bundle_path": "b"
    }))
    .expect_err("malformed concept");
    assert_eq!(error.kind.as_str(), "failed");
}

#[test]
fn contract_failures_are_failed_documents_with_the_python_message() {
    let error = handle(json!({
        "op": "graph_payload", "bundle_files": { "types/a.md": "x" }, "source_files": {},
        "generated_at": "t", "bundle_path": "b"
    }))
    .expect_err("no index");
    assert_eq!(error.kind.as_str(), "failed");
    assert_eq!(error.message, "OKF bundle index.md not found: index.md");
}
