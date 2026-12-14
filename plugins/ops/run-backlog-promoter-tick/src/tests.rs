use super::*;
use agentmesh_ops_kit::{ErrorKind, EXIT_INVALID_REQUEST};

fn collected(exit: i64, stdout: &str, stderr: &str) -> Value {
    json!({ "exit": exit, "stdout": stdout, "stderr": stderr })
}

/// The stages every tick runs, reporting an empty document.
fn count_stages() -> Map<String, Value> {
    let mut steps = Map::new();
    for (stage, _) in COUNT_STEPS {
        steps.insert(stage.to_owned(), collected(0, "{}", ""));
    }
    steps.insert("supply_topup".to_owned(), collected(0, "{}", ""));
    steps
}

fn selector_stage(document: Value) -> Value {
    collected(0, &document.to_string(), "")
}

fn tick(drain_active: bool, steps: Map<String, Value>) -> Value {
    json!({ "drain_active": drain_active, "steps": steps })
}

fn run(drain_active: bool, steps: Map<String, Value>) -> Value {
    handle(tick(drain_active, steps)).expect("valid request")
}

fn reject(request: Value) -> OpsError {
    let error = handle(request).expect_err("request must be rejected");
    assert_eq!(error.kind, ErrorKind::InvalidRequest);
    error
}

#[test]
fn lists_and_objects_are_counted_and_scalars_pass_through() {
    let mut steps = count_stages();
    steps.insert(
        "metadata_compact".to_owned(),
        collected(
            0,
            r#"{"scanned": 7, "compacted": ["a", "b"], "errors": {"read": 1}}"#,
            "",
        ),
    );
    steps.insert(
        "contract_normalize".to_owned(),
        collected(
            0,
            r#"{"scanned": "12", "normalized": true, "errors": -0.5}"#,
            "",
        ),
    );
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "decision": "stop" })),
    );

    let result = run(false, steps);
    assert_eq!(result["steps"]["metadata_compact"]["compacted"], json!(2));
    assert_eq!(result["steps"]["metadata_compact"]["errors"], json!(1));
    assert_eq!(
        result["steps"]["contract_normalize"]["scanned"],
        json!("12")
    );
    assert_eq!(
        result["steps"]["contract_normalize"]["normalized"],
        json!(true)
    );
    assert_eq!(result["steps"]["contract_normalize"]["errors"], json!(-0.5));
    // A key the payload omits reads as null, not as zero.
    assert_eq!(result["steps"]["review_coverage"]["gaps"], Value::Null);
}

#[test]
fn a_step_that_prints_no_json_is_reported_as_unparsed() {
    for stdout in ["", "not json", "42", "[]", "null", "\"text\""] {
        let mut steps = count_stages();
        steps.insert("review_reconcile".to_owned(), collected(0, stdout, "boom"));
        steps.insert(
            "selector".to_owned(),
            selector_stage(json!({ "decision": "stop" })),
        );
        let result = run(false, steps);
        assert_eq!(
            result["steps"]["review_reconcile"],
            json!({ "exit": 0, "output": "unparsed" }),
            "{stdout:?}"
        );
    }
}

#[test]
fn the_last_json_line_is_read_when_the_whole_stdout_is_not_json() {
    let mut steps = count_stages();
    steps.insert(
        "review_coverage".to_owned(),
        collected(
            0,
            "scanning 3 issues\n{\"gaps\": 3, \"streak\": null}\n",
            "",
        ),
    );
    steps.insert(
        "sdk_codemod".to_owned(),
        collected(0, "{\"candidates\": 1}\u{2028}tail without json", ""),
    );
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "decision": "stop" })),
    );

    let result = run(false, steps);
    assert_eq!(result["steps"]["review_coverage"]["gaps"], json!(3));
    assert_eq!(result["steps"]["review_coverage"]["streak"], Value::Null);
    // Python's last-line search stops at the first line it can parse while
    // walking backwards, so a trailing non-JSON line does not hide the object.
    assert_eq!(result["steps"]["sdk_codemod"]["candidates"], json!(1));
}

#[test]
fn review_drain_mode_never_reports_the_supply_topup_stage() {
    let mut steps = count_stages();
    steps.insert(
        "supply_topup".to_owned(),
        collected(0, "seed step did not print json", ""),
    );
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": [] })),
    );

    let result = run(true, steps);
    assert_eq!(result["health"], json!(HEALTH_REVIEW_DRAIN_MODE));
    assert_eq!(result["steps"]["selector"]["special_only"], json!(true));
    assert!(result["steps"].get("supply_topup").is_none());
}

#[test]
fn the_selector_stops_the_tick_on_a_fast_exit_or_a_stop_decision() {
    for document in [
        json!({ "fast_exit_required": true, "promotion_candidates": [1, 2] }),
        json!({ "decision": "stop", "promotion_candidates": [1, 2] }),
    ] {
        let mut steps = count_stages();
        steps.insert(
            "supply_topup".to_owned(),
            collected(0, r#"{"decision": "hold"}"#, ""),
        );
        steps.insert("selector".to_owned(), selector_stage(document.clone()));

        let result = run(false, steps);
        assert_eq!(result["health"], json!(HEALTH_FAST_EXIT), "{document}");
        assert_eq!(result["promoted"], json!(0));
        // A stopped tick never needs the apply stage.
        assert!(result["steps"].get("apply").is_none());
    }
}

#[test]
fn an_empty_candidate_list_is_labelled_by_drain_mode() {
    for (drain, health) in [
        (false, HEALTH_NO_CANDIDATE),
        (true, HEALTH_REVIEW_DRAIN_MODE),
    ] {
        let mut steps = count_stages();
        steps.insert(
            "selector".to_owned(),
            selector_stage(json!({ "decision": "hold", "promotion_candidates": [] })),
        );
        let result = run(drain, steps);
        assert_eq!(result["ok"], json!(true));
        assert_eq!(result["health"], json!(health));
        assert_eq!(result["promoted"], json!(0));
    }
}

#[test]
fn a_promoted_tick_reports_the_apply_rollup_and_failed_promotions_fail_it() {
    let applied = json!({
        "promotions": { "applied": [1, 2], "failed": [] },
        "age_boost": { "applied": [{ "id": 3 }], "failed": [] },
    });
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "decision": "promote", "promotion_candidates": [{"id": 1}] })),
    );
    steps.insert("apply".to_owned(), collected(0, &applied.to_string(), ""));

    let result = run(false, steps.clone());
    assert_eq!(result["ok"], json!(true));
    assert_eq!(result["health"], json!(HEALTH_PROMOTED));
    assert_eq!(result["promoted"], json!(2));
    assert_eq!(
        result["steps"]["apply"],
        json!({
            "exit": 0,
            "promoted": 2,
            "failed": 0,
            "age_boost_applied": 1,
            "age_boost_failed": 0,
        })
    );

    let mut failing = steps;
    failing.insert(
        "apply".to_owned(),
        collected(
            0,
            &json!({ "promotions": { "applied": [1], "failed": [2, 3] } }).to_string(),
            "",
        ),
    );
    let result = run(false, failing);
    assert_eq!(result["ok"], json!(false));
    assert_eq!(result["promoted"], json!(1));
    assert_eq!(result["steps"]["apply"]["failed"], json!(2));
    // An absent `age_boost` reads as an empty rollup.
    assert_eq!(result["steps"]["apply"]["age_boost_failed"], json!(0));
}

#[test]
fn a_failed_step_keeps_the_last_four_hundred_characters_of_its_error() {
    let long: String = "x".repeat(500);
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        collected(1, &long, &format!("{long}ERROR")),
    );
    let result = run(false, steps);
    assert_eq!(result["ok"], json!(false));
    assert_eq!(result["reason"], json!(REASON_SELECTOR_FAILED));
    assert_eq!(result["exit"], json!(1));
    let detail = result["detail"].as_str().unwrap();
    assert_eq!(detail.chars().count(), DETAIL_LIMIT);
    // The stderr stream wins when it is not empty, and the tail is kept.
    assert!(detail.ends_with("ERROR"), "{detail}");
    assert!(result["steps"].get("selector").is_none());

    // A non-BMP character between the boundary must not be cut in half.
    let unicode: String = "é".repeat(401);
    let mut steps = count_stages();
    steps.insert("selector".to_owned(), collected(2, &unicode, ""));
    let result = run(false, steps);
    let detail = result["detail"].as_str().unwrap();
    assert_eq!(detail.chars().count(), DETAIL_LIMIT);
    assert_eq!(detail, "é".repeat(400));
}

#[test]
fn the_result_marker_and_a_non_object_selector_document_fail_the_step() {
    // The marker alone leaves nothing to parse before it.
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        collected(0, "RUN_ONLY_RESULT_JSON: {\"decision\": \"stop\"}", ""),
    );
    let result = run(false, steps);
    assert_eq!(result["reason"], json!(REASON_SELECTOR_FAILED));
    assert_eq!(
        result["detail"],
        json!("RUN_ONLY_RESULT_JSON: {\"decision\": \"stop\"}")
    );

    // A document before the marker is what the tick reads.
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        collected(
            0,
            "{\"decision\": \"stop\"}\nRUN_ONLY_RESULT_JSON: {\"run\": 7}",
            "",
        ),
    );
    let result = run(false, steps);
    assert_eq!(result["health"], json!(HEALTH_FAST_EXIT));
    assert_eq!(result["steps"]["selector"]["decision"], json!("stop"));
}

#[test]
fn an_apply_step_without_a_document_fails_with_its_own_reason() {
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": [1] })),
    );
    steps.insert("apply".to_owned(), collected(0, "apply crashed", ""));
    let result = run(false, steps);
    assert_eq!(result["reason"], json!(REASON_APPLY_FAILED));
    assert_eq!(result["detail"], json!("apply crashed"));
    // The selector entry the tick already built is kept.
    assert_eq!(
        result["steps"]["selector"]["promotion_candidate_count"],
        json!(1)
    );
}

#[test]
fn an_absent_cap_state_reads_as_null_totals() {
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": [], "cap_state": null })),
    );
    let result = run(false, steps);
    let selector = &result["steps"]["selector"];
    assert_eq!(selector["startable_todo_total"], Value::Null);
    assert_eq!(selector["min_startable_todo_target"], Value::Null);
    assert_eq!(selector["reason"], Value::Null);
    assert_eq!(selector["skipped_summary"], Value::Null);
}

#[test]
fn a_stage_the_tick_needs_must_be_in_the_request() {
    let mut steps = count_stages();
    let error = reject(json!({ "steps": steps.clone() }));
    assert!(
        error.message.contains("steps.selector"),
        "{}",
        error.message
    );

    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": [1] })),
    );
    let error = reject(json!({ "steps": steps }));
    assert!(error.message.contains("steps.apply"), "{}", error.message);
}

#[test]
fn malformed_requests_are_invalid() {
    for request in [
        json!({}),
        json!([]),
        json!({ "steps": [] }),
        json!({ "steps": {} }),
        json!({ "drain_active": "true", "steps": {} }),
        json!({ "steps": { "metadata_compact": { "stdout": "" } } }),
        json!({ "steps": { "metadata_compact": { "exit": "0" } } }),
        json!({ "steps": { "metadata_compact": { "exit": 0, "stdout": 7 } } }),
    ] {
        reject(request);
    }

    // A selector whose candidate field is neither a list, an object nor a
    // string is outside the tick's input shape.
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": 7 })),
    );
    reject(tick(false, steps));

    // So is a truthy `promotions` that is not an object.
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "promotion_candidates": [1] })),
    );
    steps.insert("apply".to_owned(), collected(0, r#"{"promotions": 7}"#, ""));
    reject(tick(false, steps));
}

#[test]
fn the_stdio_binary_writes_the_document_or_the_error() {
    let mut steps = count_stages();
    steps.insert(
        "selector".to_owned(),
        selector_stage(json!({ "decision": "stop" })),
    );
    let request = tick(false, steps).to_string();
    let (document, code) = agentmesh_ops_kit::respond(&request, handle);
    assert_eq!(code, 0);
    assert_eq!(document["health"], json!(HEALTH_FAST_EXIT));

    let (document, code) = agentmesh_ops_kit::respond("not json", handle);
    assert_eq!(code, EXIT_INVALID_REQUEST);
    assert_eq!(document["error"]["kind"], json!("invalid_request"));
}

#[test]
fn python_strip_and_splitlines_follow_python() {
    assert_eq!(python_strip("\u{1c} text \u{3000}"), "text");
    assert_eq!(
        splitlines("a\r\nb\rc\nd\u{2028}e"),
        ["a", "b", "c", "d", "e"]
    );
    assert_eq!(splitlines("a\n"), ["a"]);
    assert!(splitlines("").is_empty());
    assert_eq!(json_output("  {\"a\": 1}  "), Some(json!({ "a": 1 })));
    assert_eq!(json_output("no json here"), None);
}
