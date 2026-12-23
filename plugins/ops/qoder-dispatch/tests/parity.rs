use std::path::Path;

use serde_json::{json, Value};

fn handle(request: Value) -> Result<Value, agentmesh_ops_kit::OpsError> {
    agentmesh_ops_qoder_dispatch::handle(request)
}

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases = agentmesh_ops_kit::check_parity(&testdata(), handle)
        .expect("qoder-dispatch cases should match Python output");
    assert!(cases >= 300, "expected the full fixture set, got {cases}");
}

#[test]
fn fixtures_cover_every_operation_and_branch() {
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };
    for op in [
        "plan",
        "off_peak",
        "qoder_runs",
        "qoder_result",
        "paid_pools_walled",
    ] {
        assert!(of_op(op).len() >= 10, "too few `{op}` fixtures");
    }

    // Every action kind and every fallback reason is pinned by a plan fixture.
    let actions: Vec<&Value> = of_op("plan")
        .into_iter()
        .flat_map(|case| case.expected["actions"].as_array().into_iter().flatten())
        .collect();
    for kind in [
        "dispatch",
        "wait_capacity",
        "wait_qoder",
        "skip_assigned",
        "return",
        "fallback",
    ] {
        assert!(
            actions.iter().any(|action| action["action"] == kind),
            "no plan fixture with action {kind}"
        );
    }
    for reason in ["qoder_timeout", "qoder_never_started", "qoder_run_failed"] {
        assert!(
            actions.iter().any(|action| action["reason"] == reason),
            "no plan fixture with reason {reason}"
        );
    }
    for status in ["error", "cancelled", "canceled", "timed_out"] {
        let reason = format!("qoder_run_{status}");
        assert!(
            actions
                .iter()
                .any(|action| action["reason"] == reason.as_str()),
            "no plan fixture with reason {reason}"
        );
    }
    for result in ["success", "no_change", "failed", "missing"] {
        assert!(
            actions.iter().any(|action| action["result"] == result),
            "no plan fixture returning {result}"
        );
    }
    assert!(
        actions.iter().any(|action| action["error"]
            .as_str()
            .is_some_and(|error| error.chars().count() == 300)),
        "no plan fixture with a truncated error"
    );
    assert!(
        actions
            .iter()
            .any(|action| action["window"] == "off_peak" && action["agent_id"] == "cheap"),
        "no off-peak dispatch to the cheap agent"
    );
    assert!(of_op("plan")
        .iter()
        .any(|case| case.expected["paid_walled"] == true));
    assert!(of_op("plan")
        .iter()
        .any(|case| case.expected["actions"] == json!([])));

    let walls = of_op("paid_pools_walled");
    assert!(walls.iter().any(|case| case.expected == json!(true)));
    assert!(walls.iter().any(|case| case.expected == json!(false)));
    let windows = of_op("off_peak");
    assert!(windows.iter().any(|case| case.expected == json!(true)));
    assert!(windows.iter().any(|case| case.expected == json!(false)));
    let results = of_op("qoder_result");
    assert!(results.iter().any(|case| case.expected == json!("missing")));
}

fn plan_request(now: &str, todo: Value, assignees: Value, runs: Value, messages: Value) -> Value {
    json!({
        "op": "plan",
        "config": {
            "workflow_id": "wf", "peak_agent_id": "peak", "offpeak_agent_id": "cheap",
            "offpeak_utc": [14, 24], "cap_peak": 1, "cap_offpeak": 3,
            "child_timeout_minutes": 90,
        },
        "now": now,
        "paid_walled": false,
        "workflow_response": {"workflow": {"project_ids": ["p1"]}},
        "todo_response": todo,
        "assignee_responses": assignees,
        "runs_by_source": runs,
        "messages_by_run": messages,
    })
}

fn source(id: &str, extra: &Value) -> Value {
    let mut value = json!({
        "id": id, "identifier": format!("DOT-{id}"), "project_id": "p1", "status": "todo",
    });
    for (key, entry) in extra.as_object().expect("extra is an object") {
        value[key] = entry.clone();
    }
    value
}

#[test]
fn rules_that_parity_must_notice() {
    let peak = "2026-12-02T03:00:00+00:00";
    let busy = source("s1", &json!({"assignee_id": "peak"}));
    let running = json!({"s1": {"runs": [
        {"id": "r1", "status": "running", "agent_id": "peak", "created_at": peak, "started_at": peak}
    ]}});

    // The timeout is strict: exactly `child_timeout_minutes` still waits.
    let waits = handle(plan_request(
        "2026-12-02T04:30:00+00:00",
        json!({"issues": [busy]}),
        json!({"peak": {"issues": [busy]}}),
        running.clone(),
        json!({}),
    ))
    .expect("valid plan");
    assert_eq!(waits["actions"][0]["action"], "wait_qoder");
    let falls_back = handle(plan_request(
        "2026-12-02T04:30:01+00:00",
        json!({"issues": [busy]}),
        json!({"peak": {"issues": [busy]}}),
        running,
        json!({}),
    ))
    .expect("valid plan");
    assert_eq!(falls_back["actions"][0]["action"], "fallback");
    assert_eq!(falls_back["actions"][0]["cancel_run"], "r1");
    assert_eq!(falls_back["busy"], 1);

    // Rows that are not objects never panic: they are skipped (Python raises).
    let skipped = handle(plan_request(
        peak,
        json!({"issues": [null, 7, "x", source("s1", &json!({}))]}),
        json!({"peak": null}),
        json!({}),
        json!({}),
    ))
    .expect("null rows are skipped");
    assert_eq!(skipped["actions"].as_array().map(Vec::len), Some(1));

    // A naive timestamp is unreadable (Python raises on the subtraction), so the
    // run keeps waiting however old the clock says it is.
    let naive = handle(plan_request(
        "2026-12-09T03:00:00+00:00",
        json!({"issues": [busy]}),
        json!({"peak": {"issues": [busy]}}),
        json!({"s1": {"runs": [
            {"id": "r1", "status": "running", "agent_id": "peak", "started_at": "2026-12-02T03:00:00"}
        ]}}),
        json!({}),
    ))
    .expect("valid plan");
    assert_eq!(naive["actions"][0]["action"], "wait_qoder");

    // The result marker is matched by hand: bold, backticks and whitespace.
    let result = |content: &str| {
        handle(
            json!({"op": "qoder_result", "messages_response": {"messages": [
                {"type": "text", "seq": 1, "content": content}
            ]}}),
        )
        .expect("valid request")
    };
    assert_eq!(result("**QODER_RESULT**:\n  `no_change`"), "no_change");
    assert_eq!(result("QODER_RESULT: x then QODER_RESULT: ok"), "x");
    assert_eq!(result("QODER_RESULT: 1 then QODER_RESULT: ok"), "ok");
    assert_eq!(result("qoder_result: ok"), "missing");

    // The wall needs both pools down and fails closed.
    let wall = |text: Value| {
        handle(json!({"op": "paid_pools_walled", "state_text": text})).expect("valid request")
    };
    assert_eq!(
        wall(json!(
            r#"{"walls": {"go": "weekly", "opendesign": "walled"}}"#
        )),
        true
    );
    assert_eq!(
        wall(json!(r#"{"walls": {"go": "ok", "opendesign": "walled"}}"#)),
        false
    );
    assert_eq!(wall(json!(r#"{"walls": "walled"}"#)), false);
    assert_eq!(wall(Value::Null), false);
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let good = plan_request(
        "2026-12-02T03:00:00+00:00",
        json!({"issues": []}),
        json!({}),
        json!({}),
        json!({}),
    );
    let without = |key: &str| {
        let mut request = good.clone();
        request.as_object_mut().expect("object").remove(key);
        request
    };
    let with = |key: &str, value: Value| {
        let mut request = good.clone();
        request[key] = value;
        request
    };
    let with_config = |key: &str, value: Value| {
        let mut request = good.clone();
        request["config"][key] = value;
        request
    };
    let without_config = |key: &str| {
        let mut request = good.clone();
        request["config"]
            .as_object_mut()
            .expect("object")
            .remove(key);
        request
    };
    assert!(handle(good.clone()).is_ok());
    // Optional config keys may be absent.
    assert!(handle(without_config("offpeak_agent_id")).is_ok());
    assert!(handle(with_config("cap_paid_walled", Value::Null)).is_ok());

    let mut rejected = vec![
        Value::Null,
        json!([]),
        json!("plan"),
        json!({ "now": "x" }),
        json!({ "op": 3 }),
        json!({ "op": "unknown" }),
        json!({ "op": "apply" }),
        json!({ "op": "off_peak" }),
        json!({ "op": "off_peak", "now": "2026-12-02T03:00:00+00:00" }),
        json!({ "op": "off_peak", "now": "2026-12-02T03:00:00+00:00", "window": [14] }),
        json!({ "op": "off_peak", "now": "2026-12-02T03:00:00+00:00", "window": [14, "24"] }),
        json!({ "op": "off_peak", "now": "2026-12-02T03:00:00", "window": [14, 24] }),
        json!({ "op": "off_peak", "now": 5, "window": [14, 24] }),
        json!({ "op": "off_peak", "now": "nope", "window": [14, 24] }),
        json!({ "op": "qoder_runs", "runs_response": [] }),
        json!({ "op": "qoder_runs", "agents": [] }),
        json!({ "op": "qoder_runs", "runs_response": [], "agents": "peak" }),
        json!({ "op": "qoder_runs", "runs_response": [], "agents": [1] }),
        json!({ "op": "qoder_result" }),
        json!({ "op": "paid_pools_walled" }),
        json!({ "op": "paid_pools_walled", "state_text": 5 }),
        json!({ "op": "paid_pools_walled", "state_text": {} }),
        json!({ "op": "plan" }),
    ];
    for key in [
        "config",
        "now",
        "paid_walled",
        "workflow_response",
        "todo_response",
        "assignee_responses",
        "runs_by_source",
        "messages_by_run",
    ] {
        rejected.push(without(key));
    }
    rejected.extend([
        with("config", json!("x")),
        with("config", json!([])),
        with("paid_walled", json!("yes")),
        with("paid_walled", Value::Null),
        with("now", json!("2026-12-02T03:00:00")),
        with("assignee_responses", json!([])),
        with("runs_by_source", json!("x")),
        with("messages_by_run", Value::Null),
    ]);
    for key in [
        "workflow_id",
        "peak_agent_id",
        "offpeak_utc",
        "cap_peak",
        "cap_offpeak",
        "child_timeout_minutes",
    ] {
        rejected.push(without_config(key));
    }
    rejected.extend([
        with_config("workflow_id", json!(3)),
        with_config("peak_agent_id", json!(null)),
        with_config("offpeak_agent_id", json!(5)),
        with_config("offpeak_utc", json!([14])),
        with_config("offpeak_utc", json!([14, 24, 1])),
        with_config("offpeak_utc", json!(["14", "24"])),
        with_config("offpeak_utc", json!([14.5, 24])),
        with_config("cap_peak", json!("1")),
        with_config("cap_peak", json!(1.5)),
        with_config("cap_offpeak", json!(null)),
        with_config("cap_paid_walled", json!("3")),
        with_config("cap_paid_walled", json!(true)),
        with_config("child_timeout_minutes", json!("90")),
        with_config("child_timeout_minutes", json!(null)),
    ]);
    // A source without an id or identifier cannot be planned.
    rejected.push(with(
        "todo_response",
        json!({"issues": [{"project_id": "p1", "status": "todo", "identifier": "DOT-1"}]}),
    ));
    rejected.push(with(
        "todo_response",
        json!({"issues": [{"project_id": "p1", "status": "todo", "id": "s1"}]}),
    ));
    for request in rejected {
        let error = handle(request.clone()).expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
