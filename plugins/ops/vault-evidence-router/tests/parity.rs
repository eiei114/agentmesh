use std::path::Path;

use agentmesh_ops_vault_evidence_router::{
    handle, AGENT_RUN_MARKERS, DECISION_MARKERS, REVIEWED_SCOPE_MARKERS,
};
use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

fn of_op(cases: &[agentmesh_ops_kit::ParityCase], op: &str) -> Vec<agentmesh_ops_kit::ParityCase> {
    cases
        .iter()
        .filter(|case| case.input["op"] == op)
        .cloned()
        .collect()
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("vault-evidence-router cases should match Python output");
    assert!(count >= 100, "expected the full fixture set, got {count}");
}

#[test]
fn fixtures_exercise_every_marker_of_every_category() {
    let cases = of_op(&cases(), "classify");
    let queries: Vec<String> = cases
        .iter()
        .map(|case| case.input["query"].as_str().unwrap().to_lowercase())
        .collect();
    let routed_to = |marker: &str, kind: Option<&str>, reason: &str| {
        cases.iter().any(|case| {
            case.input["query"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(marker)
                && case.expected["reason"] == reason
                && case.expected["kind"] == kind.map_or(Value::Null, |kind| json!(kind))
        })
    };
    for marker in DECISION_MARKERS {
        assert!(
            routed_to(marker, None, "ambiguous_or_unreviewed_namespace"),
            "no unscoped fixture for decision marker {marker}"
        );
        assert!(
            routed_to(marker, Some("Decision"), "decision_evidence_intent"),
            "no scoped fixture for decision marker {marker}"
        );
    }
    for marker in AGENT_RUN_MARKERS {
        assert!(
            routed_to(marker, Some("AgentRun"), "agent_run_evidence_intent"),
            "no fixture for agent run marker {marker}"
        );
    }
    for marker in REVIEWED_SCOPE_MARKERS {
        assert!(
            routed_to(marker, Some("Decision"), "decision_evidence_intent"),
            "no decision fixture gated by scope marker {marker}"
        );
        assert!(
            queries.iter().any(|query| query.contains(marker)
                && !DECISION_MARKERS.iter().any(|d| query.contains(d))
                && !AGENT_RUN_MARKERS.iter().any(|a| query.contains(a))),
            "no scope-marker-only fixture for {marker}"
        );
    }
}

#[test]
fn marker_lists_are_the_python_lists() {
    assert_eq!(DECISION_MARKERS.len(), 13);
    assert_eq!(AGENT_RUN_MARKERS.len(), 10);
    assert_eq!(REVIEWED_SCOPE_MARKERS.len(), 10);
    assert_eq!(DECISION_MARKERS[..2], ["なぜ", "理由"]);
    assert_eq!(AGENT_RUN_MARKERS[2], "run結果");
    assert_eq!(REVIEWED_SCOPE_MARKERS[9], "vault split");
}

#[test]
fn fixtures_cover_every_route_branch() {
    let routes = of_op(&cases(), "evaluate_route");
    for reason in [
        "ambiguous_or_unreviewed_namespace",
        "general_vault_search",
        "caller_forced_evidence",
        "decision_evidence_intent",
        "agent_run_evidence_intent",
        "contract_not_found",
        "agentmesh_unavailable",
        "agentmesh_compile_failed",
        "agentmesh_invalid_json",
        "agentmesh_invalid_packet",
        "agentmesh_timeout",
        "agentmesh_start_failed",
    ] {
        assert!(
            routes.iter().any(|case| case.expected["reason"] == reason),
            "no route fixture for {reason}"
        );
    }
    let packet =
        |case: &&agentmesh_ops_kit::ParityCase| case.expected["route"] == "agentmesh_evidence";
    let valid: Vec<_> = routes.iter().filter(packet).collect();
    for (graph_used, fallback_required) in
        [(true, false), (true, true), (false, false), (false, true)]
    {
        assert!(
            valid
                .iter()
                .any(|case| case.expected["graph_used"] == graph_used
                    && case.expected["fallback_required"] == fallback_required),
            "no packet fixture with graph_used={graph_used} fallback_required={fallback_required}"
        );
    }
    assert!(routes
        .iter()
        .any(|case| case.expected["exit_code"].is_i64()));
    assert!(
        routes
            .iter()
            .any(|case| case.expected["fallback_required"] == false
                && case.expected["route"] == "qmd")
    );
}

#[test]
fn compile_command_argument_order_is_pinned() {
    let command = handle(json!({
        "op": "build_compile_command",
        "executable": "agentmesh-test",
        "root": "/r",
        "query_path": "/r/.pi-subagents/q.txt",
        "kind": "AgentRun",
        "namespace": "lane:x",
    }))
    .expect("command");
    assert_eq!(
        command,
        json!([
            "agentmesh-test",
            "evidence",
            "compile",
            "--root",
            "/r",
            "--contract",
            "4_Project/Multica-Agent-Strategy/Research/okf-evidence-compiler-contract-v2.md",
            "--query-file",
            ".pi-subagents/q.txt",
            "--kind",
            "AgentRun",
            "--namespace",
            "lane:x",
            "--mode",
            "hybrid",
            "--graph",
            "4_Project/Multica-Agent-Strategy/Data/okf-evidence-derived-graph-v2.json",
        ])
    );
}

#[test]
fn the_result_never_carries_the_query_text() {
    let result = handle(json!({
        "op": "evaluate_route",
        "query": "SECRET-QUERY-TEXT agentrun",
        "contract_exists": true,
        "agentmesh_available": true,
        "runner": { "outcome": "completed", "returncode": 0, "stdout": "{\"evidence\": [1]}" },
    }))
    .expect("route");
    assert!(!result.to_string().contains("SECRET-QUERY-TEXT"));
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let reached = |extra: Value| {
        let mut request = json!({
            "op": "evaluate_route",
            "query": "agentrun",
            "contract_exists": true,
            "agentmesh_available": true,
            "runner": { "outcome": "timeout" },
        });
        for (key, value) in extra.as_object().unwrap() {
            request[key] = value.clone();
        }
        request
    };
    for request in [
        Value::Null,
        json!([]),
        json!("classify"),
        json!({ "query": "x" }),
        json!({ "op": 1 }),
        json!({ "op": "unknown" }),
        json!({ "op": "classify" }),
        json!({ "op": "classify", "query": 1 }),
        json!({ "op": "build_compile_command", "executable": "a", "root": "/r", "kind": "Decision" }),
        json!({ "op": "build_compile_command", "executable": "a", "root": "/r",
                "query_path": "/elsewhere/q.txt", "kind": "Decision" }),
        json!({ "op": "build_compile_command", "executable": "a", "root": "/r",
                "query_path": "/r/q.txt", "kind": "Decision", "namespace": 1 }),
        json!({ "op": "evaluate_route" }),
        json!({ "op": "evaluate_route", "query": "agentrun" }),
        json!({ "op": "evaluate_route", "query": "agentrun", "contract_exists": true }),
        json!({ "op": "evaluate_route", "query": "agentrun", "contract_exists": true,
                "agentmesh_available": true }),
        reached(json!({ "force_kind": 3 })),
        reached(json!({ "contract_exists": "yes" })),
        reached(json!({ "runner": "timeout" })),
        reached(json!({ "runner": { "outcome": "exploded" } })),
        reached(json!({ "runner": { "outcome": "completed" } })),
        reached(json!({ "runner": { "outcome": "completed", "returncode": "0" } })),
        reached(json!({ "runner": { "outcome": "completed", "returncode": 0, "stdout": 5 } })),
    ] {
        let error = handle(request.clone()).expect_err(&format!("{request} should be rejected"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
