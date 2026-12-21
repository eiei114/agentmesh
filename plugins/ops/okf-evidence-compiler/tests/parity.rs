use std::collections::BTreeSet;
use std::path::Path;

use agentmesh_ops_kit::{ErrorKind, ParityCase};
use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

/// `{"$repeat": [unit, times]}` stands for `unit * times` (see the README).
fn expand(value: Value) -> Value {
    match value {
        Value::Object(map) if map.len() == 1 && map.contains_key("$repeat") => {
            let spec = map["$repeat"].as_array().expect("repeat spec");
            let unit = spec[0].as_str().expect("repeat unit");
            let times = usize::try_from(spec[1].as_u64().expect("repeat count")).unwrap();
            Value::String(unit.repeat(times))
        }
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, expand(v))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(expand).collect()),
        other => other,
    }
}

fn run(input: Value) -> Result<Value, agentmesh_ops_kit::OpsError> {
    agentmesh_ops_okf_evidence_compiler::handle(expand(input))
}

fn cases() -> Vec<ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load")
}

#[test]
fn python_fixtures_match() {
    let count = agentmesh_ops_kit::check_parity(&testdata(), run)
        .expect("okf-evidence-compiler cases should match Python output");
    assert!(count >= 500, "expected full branch coverage, got {count}");
}

fn of_op<'a>(cases: &'a [ParityCase], op: &str) -> Vec<&'a ParityCase> {
    cases.iter().filter(|case| case.input["op"] == op).collect()
}

fn error_codes(cases: &[&ParityCase]) -> BTreeSet<String> {
    cases
        .iter()
        .filter(|case| case.expected["ok"] == json!(false))
        .map(|case| case.expected["error"]["code"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = cases();
    for op in [
        "load_contract",
        "validate_request",
        "qmd_path",
        "path_allowed",
        "node_serves_default",
        "graph_expand",
        "manifest_scan",
        "split_note",
        "extract_fields",
        "decision_scope_allows",
        "compile_packet",
    ] {
        assert!(of_op(&cases, op).len() >= 10, "too few fixtures for {op}");
    }
}

#[test]
fn fixtures_pin_every_error_code_and_message() {
    let cases = cases();
    let all: Vec<&ParityCase> = cases.iter().collect();
    let codes = error_codes(&all);
    for code in [
        "invalid_contract",
        "invalid_kind",
        "invalid_query",
        "invalid_namespace",
        "invalid_sensitivity",
        "invalid_limit",
        "invalid_mode",
        "invalid_decision_scope",
        "invalid_decision_record",
    ] {
        assert!(codes.contains(code), "no fixture for error code {code}");
    }
    let problems: BTreeSet<&str> = cases
        .iter()
        .filter_map(|case| case.expected["error"]["problem"].as_str())
        .collect();
    for message in [
        "v2 YAML contract was not found",
        "evaluation fixture IDs must be exactly Q01..Q20",
        "namespace or evaluation source is missing",
        "query must be non-empty and at most 32 KiB",
        "sensitivity ceiling must be public, internal, or private",
        "max_sources or timeout is outside the pilot bounds",
    ] {
        assert!(
            problems.contains(message),
            "no fixture for message {message}"
        );
    }
}

#[test]
fn fixtures_cover_packet_statuses_and_trace_codes() {
    let cases = cases();
    let packets = of_op(&cases, "compile_packet");
    let statuses: BTreeSet<&str> = packets
        .iter()
        .filter_map(|case| case.expected["status"].as_str())
        .collect();
    for status in ["complete", "partial", "no_evidence"] {
        assert!(statuses.contains(status), "no packet fixture for {status}");
    }
    let claims: BTreeSet<&str> = packets
        .iter()
        .flat_map(|case| case.expected["claims"].as_array().into_iter().flatten())
        .filter_map(|claim| claim["support_status"].as_str())
        .collect();
    for status in ["supported", "conflicting", "unresolved"] {
        assert!(claims.contains(status), "no claim fixture for {status}");
    }
    let fallbacks: BTreeSet<&str> = packets
        .iter()
        .filter_map(|case| case.expected["fallback_reason"].as_str())
        .collect();
    for reason in [
        "hard_timeout",
        "excerpt_truncated",
        "unsupported_schema",
        "stale_graph",
        "graph_hash_mismatch",
        "invalid_graph",
        "invalid_file",
        "unsafe_graph",
        "no_graph_seed",
        "qmd_unavailable",
        "qmd_timeout",
    ] {
        assert!(
            fallbacks.contains(reason),
            "no packet fixture for fallback {reason}"
        );
    }
    let reasons: BTreeSet<&str> = packets
        .iter()
        .flat_map(|case| {
            case.expected["trace"]["stages"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .flat_map(|stage| stage["reason_codes"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    for code in [
        "non_serving_decision",
        "restricted_path",
        "derived_artifact",
        "outside_namespace",
        "expansion_limited",
        "deterministic_lexical_relaxation",
    ] {
        assert!(reasons.contains(code), "no trace fixture for {code}");
    }
    assert!(
        packets
            .iter()
            .any(|case| case.expected["health"]["provenance_complete"] == json!(true)),
        "no provenance fixture"
    );
    // Python can never report the `fallback` status; no fixture may either.
    assert!(!statuses.contains("fallback"));
}

#[test]
fn fixtures_cover_the_truncation_loop() {
    let cases = cases();
    let truncated: Vec<&ParityCase> = of_op(&cases, "compile_packet")
        .into_iter()
        .filter(|case| case.expected["fallback_reason"] == json!("excerpt_truncated"))
        .collect();
    assert!(truncated.len() >= 4, "expected several truncation fixtures");
    assert!(
        truncated.iter().any(|case| case.expected["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["excerpt"] == json!(""))),
        "no fixture empties every excerpt"
    );
    assert!(
        truncated.iter().any(|case| case.expected["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["excerpt"] != json!(""))),
        "no fixture stops with non-empty excerpts"
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let contract = json!({
        "namespaces": {"n": ["r"]},
        "default_sensitivity": {"n": "internal"},
        "restricted_fragments": [],
        "evaluation_source": "s",
        "fixture_ids": [],
        "agent_run_ids": [],
    });
    let request = json!({"kind": "Decision", "query": "q", "namespace": "n"});
    for bad in [
        Value::Null,
        json!([]),
        json!({}),
        json!({"op": 7}),
        json!({"op": "unknown"}),
        json!({"op": "load_contract"}),
        json!({"op": "load_contract", "text": 1}),
        json!({"op": "qmd_path"}),
        json!({"op": "qmd_path", "value": "qmd://a"}),
        json!({"op": "validate_request", "request": request}),
        json!({"op": "validate_request", "contract": contract}),
        json!({"op": "validate_request", "contract": contract, "request": []}),
        json!({"op": "validate_request", "contract": contract, "request": {"kind": "Decision"}}),
        json!({"op": "validate_request", "contract": contract, "request": {"kind": "Decision", "query": "q", "namespace": "n", "max_sources": "6"}}),
        json!({"op": "validate_request", "contract": contract, "request": {"kind": "Decision", "query": "q", "namespace": "n", "max_sources": 1.5}}),
        json!({"op": "validate_request", "contract": contract, "request": {"kind": "Decision", "query": 1, "namespace": "n"}}),
        json!({"op": "validate_request", "contract": {}, "request": request}),
        json!({"op": "validate_request", "contract": {"namespaces": {"n": [1]}}, "request": request}),
        json!({"op": "validate_request", "contract_text": 1, "request": request}),
        json!({"op": "path_allowed", "contract": contract, "request": request}),
        json!({"op": "path_allowed", "contract": contract, "request": {"kind": "Decision", "query": "q", "namespace": "missing"}, "path": "x"}),
        json!({"op": "node_serves_default"}),
        json!({"op": "node_serves_default", "node": []}),
        json!({"op": "node_serves_default", "node": {"type": "Decision", "status": []}}),
        json!({"op": "node_serves_default", "node": {"type": "Decision", "status": 1.5}}),
        json!({"op": "graph_expand", "seeds": []}),
        json!({"op": "graph_expand", "graph": {}, "seeds": "x"}),
        json!({"op": "graph_expand", "graph": {}, "seeds": [1]}),
        json!({"op": "graph_expand", "graph": {"nodes": {}}, "seeds": []}),
        json!({"op": "graph_expand", "graph": {"nodes": [1]}, "seeds": []}),
        json!({"op": "graph_expand", "graph": {"nodes": [{}]}, "seeds": []}),
        json!({"op": "graph_expand", "graph": {"nodes": [{"id": []}]}, "seeds": []}),
        json!({"op": "graph_expand", "graph": {}, "seeds": [], "fanout": -1}),
        json!({"op": "graph_expand", "graph": {}, "seeds": [], "max_hops": "2"}),
        json!({"op": "graph_expand", "graph": {"nodes": [{"id": "a", "source_path": "a"}, {"id": "b", "source_path": "b"}], "edges": [{"from_id": "a", "to_id": "b", "origin": "explicit", "review_status": "accepted"}]}, "seeds": ["a"]}),
        json!({"op": "manifest_scan", "contract": contract, "request": request}),
        json!({"op": "manifest_scan", "contract": contract, "request": request, "notes": [1]}),
        json!({"op": "manifest_scan", "contract": contract, "request": request, "notes": [{"path": "a"}]}),
        json!({"op": "split_note"}),
        json!({"op": "extract_fields", "kind": "Decision"}),
        json!({"op": "extract_fields", "text": "x"}),
        json!({"op": "decision_scope_allows", "scope": "current"}),
        json!({"op": "decision_scope_allows", "fields": {"record_status": 1}, "scope": "current"}),
        json!({"op": "decision_scope_allows", "fields": {}}),
        json!({"op": "compile_packet", "contract": contract}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "duration_ms": 1}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": -1}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": 1}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": 1, "discovery": {"seeds": "x"}}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": 1, "discovery": {"seeds": [], "error": 1}}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": 1, "discovery": {"seeds": []}, "deadline_after_sources": -1}),
        json!({"op": "compile_packet", "contract": contract, "request": request, "notes": [], "generated_at": "t", "duration_ms": 1, "discovery": {"seeds": []}, "deadline_after_sources": "1"}),
    ] {
        let error = agentmesh_ops_okf_evidence_compiler::handle(bad.clone())
            .expect_err(&format!("request should be rejected: {bad}"));
        assert_eq!(error.kind, ErrorKind::InvalidRequest, "{bad}");
    }
}

#[test]
fn a_valid_compile_request_without_discovery_needs_graph_only() {
    let contract = json!({
        "namespaces": {"n": ["r"]},
        "default_sensitivity": {"n": "internal"},
        "restricted_fragments": [],
        "evaluation_source": "s",
        "fixture_ids": [],
        "agent_run_ids": [],
    });
    let base = |mode: &str| {
        json!({
            "op": "compile_packet", "contract": contract, "notes": [],
            "request": {"kind": "Decision", "query": "q", "namespace": "n", "mode": mode},
            "generated_at": "t", "duration_ms": 1,
        })
    };
    assert!(agentmesh_ops_okf_evidence_compiler::handle(base("hybrid")).is_err());
    assert!(agentmesh_ops_okf_evidence_compiler::handle(base("graph_only")).is_ok());
}
