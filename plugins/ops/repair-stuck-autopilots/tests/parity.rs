use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_repair_stuck_autopilots::handle;
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    let cases = check_parity(&testdata(), handle).unwrap();
    assert!(cases > 250, "only {cases} parity cases");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-repair-stuck-autopilots"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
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
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        match case.expected.get("error") {
            None => {
                assert!(out.status.success(), "{}: {out:?}", case.name);
                assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
            }
            Some(error) => {
                assert_eq!(error["kind"], "failed", "{}", case.name);
                assert_eq!(out.status.code(), Some(1), "{}: {out:?}", case.name);
                assert!(!out.stderr.is_empty(), "{}", case.name);
            }
        }
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    let run = json!({"status": "failed"});
    for input in [
        "not JSON".to_owned(),
        "[]".to_owned(),
        "7".to_owned(),
        "null".to_owned(),
        "{}".to_owned(),
        r#"{"op":7}"#.to_owned(),
        r#"{"op":"unsupported"}"#.to_owned(),
        r#"{"operation":"run_outcome","run":{}}"#.to_owned(),
        r#"{"op":"run_outcome"}"#.to_owned(),
        r#"{"op":"run_outcome","run":[]}"#.to_owned(),
        r#"{"op":"run_outcome","run":"failed"}"#.to_owned(),
        r#"{"op":"external_failure_class"}"#.to_owned(),
        r#"{"op":"stuck_evidence"}"#.to_owned(),
        r#"{"op":"stuck_evidence","runs":{}}"#.to_owned(),
        r#"{"op":"stuck_evidence","runs":[7]}"#.to_owned(),
        r#"{"op":"stuck_evidence","runs":[],"needed":"2"}"#.to_owned(),
        r#"{"op":"stuck_evidence","runs":[],"needed":1.5}"#.to_owned(),
        r#"{"op":"open_jobs"}"#.to_owned(),
        r#"{"op":"open_jobs","issues":{}}"#.to_owned(),
        r#"{"op":"open_jobs","issues":[[]]}"#.to_owned(),
        r#"{"op":"native_todo_handler"}"#.to_owned(),
        r#"{"op":"native_todo_handler","project_response":{}}"#.to_owned(),
        r#"{"op":"native_todo_handler","project_response":{"project":null},"workflow_response":{}}"#
            .to_owned(),
        r#"{"op":"native_todo_handler","project_response":{"workflow_id":"w"},"workflow_response":{"workflow":[]}}"#
            .to_owned(),
        r#"{"op":"native_todo_handler","project_response":{"workflow_id":"w"},"workflow_response":{"steps":"x"}}"#
            .to_owned(),
        r#"{"op":"native_todo_handler","project_response":{"workflow_id":"w"},"workflow_response":{"steps":[7]}}"#
            .to_owned(),
        r#"{"op":"native_todo_handler","project_response":{"workflow_id":"w"},"workflow_response":{"steps":[{"status_key":"todo","handler":"x"}]}}"#
            .to_owned(),
        r#"{"op":"job_body","autopilot":{}}"#.to_owned(),
        r#"{"op":"job_body","autopilot":[],"evidence":[]}"#.to_owned(),
        r#"{"op":"job_body","autopilot":{},"evidence":{}}"#.to_owned(),
        r#"{"op":"job_body","autopilot":{},"evidence":[7]}"#.to_owned(),
        r#"{"op":"job_body","autopilot":{},"evidence":[{"id":"r"}]}"#.to_owned(),
        r#"{"op":"job_body","autopilot":{},"evidence":[{"result_text":{}}]}"#.to_owned(),
        r#"{"op":"plan_repair"}"#.to_owned(),
        plan_without("autopilots_response"),
        plan_without("runs_by_autopilot"),
        plan_without("issues"),
        plan_without("attempts"),
        plan_without("now"),
        plan_without("project_response"),
        plan_without("workflow_response"),
        plan_without("lane_slots"),
        plan_with("now", json!("yesterday")),
        plan_with("now", json!("2026-11-15T12:00:00")),
        plan_with("now", json!(7)),
        plan_with("autopilots_response", json!("x")),
        plan_with("autopilots_response", json!({"autopilots": {"a": 1}})),
        plan_with("autopilots_response", json!([7])),
        plan_with("autopilots_response", json!([{"status": "active"}])),
        plan_with("runs_by_autopilot", json!([])),
        plan_with("runs_by_autopilot", json!({"ap1": {"runs": null}})),
        plan_with("runs_by_autopilot", json!({"ap1": {"runs": {}}})),
        plan_with("runs_by_autopilot", json!({"ap1": [7]})),
        plan_with("issues", json!({})),
        plan_with("issues", json!([7])),
        plan_with("attempts", json!([])),
        plan_with("attempts", json!({"ap1": 7})),
        plan_with("attempts", json!({"ap1": [1]})),
        plan_with("lane_slots", json!({})),
        plan_with("lane_slots", json!([7])),
        plan_with("lane_slots", json!([{"lane": "a"}])),
        plan_with("lane_slots", json!([{"slots": 1}])),
        plan_with("lane_slots", json!([{"lane": "a", "slots": "1"}])),
        plan_with("lane_slots", json!([{"lane": 1, "slots": 1}])),
        plan_with(
            "lane_slots",
            json!([{"lane": "a", "slots": 1}, {"lane": "a", "slots": 2}]),
        ),
        // a malformed project wrapper fails once a candidate needs the handler
        plan_with("project_response", json!({"project": 7})),
    ] {
        let out = stdio(&input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
    }
    // Control: the well-formed request the cases above mutate is accepted.
    assert!(stdio(&plan_request().to_string()).status.success());
    assert!(stdio(&json!({"op": "run_outcome", "run": run}).to_string())
        .status
        .success());
}

fn plan_request() -> Value {
    json!({
        "op": "plan_repair",
        "autopilots_response": {"autopilots": [{"id": "ap1", "title": "T", "status": "active"}]},
        "runs_by_autopilot": {"ap1": {"runs": [
            {"status": "failed", "created_at": "2026-11-08"},
            {"status": "failed", "created_at": "2026-11-01"}
        ]}},
        "issues": [],
        "attempts": {},
        "now": "2026-11-15T12:00:00Z",
        "project_response": {},
        "workflow_response": {},
        "lane_slots": [{"lane": "lane-a", "slots": 1}]
    })
}

fn plan_with(key: &str, value: Value) -> String {
    let mut request = plan_request();
    request[key] = value;
    request.to_string()
}

fn plan_without(key: &str) -> String {
    let mut request = plan_request();
    request.as_object_mut().unwrap().remove(key);
    request.to_string()
}

fn cases_for(prefix: &str) -> Vec<(String, Value, Value)> {
    load_parity_cases(&testdata())
        .unwrap()
        .into_iter()
        .filter(|case| case.name.starts_with(prefix))
        .map(|case| (case.name, case.input, case.expected))
        .collect()
}

/// Every outcome kind, status and text shape the acceptance criteria name.
#[test]
fn outcome_classification_is_covered() {
    let cases = cases_for("run-outcome-");
    let stuck = cases.iter().filter(|c| c.2 == "stuck").count();
    let ok = cases.iter().filter(|c| c.2 == "ok").count();
    assert!(stuck >= 25 && ok >= 25, "stuck {stuck}, ok {ok}");
    let names: BTreeSet<&str> = cases.iter().map(|c| c.0.as_str()).collect();
    for name in [
        "run-outcome-uppercase-status-blocked",
        "run-outcome-uppercase-ok-false",
        "run-outcome-result-nested-dict",
        "run-outcome-result-nested-list",
        "run-outcome-result-number",
        "run-outcome-ok-falsey-prefix",
        "run-outcome-failure-reason-truthy-0",
        "run-outcome-failure-reason-falsy-0",
    ] {
        assert!(names.contains(name), "no fixture {name}");
    }
}

/// Both external classes, the unknown reason and the exact-versus-marker split.
#[test]
fn external_failure_separation_is_covered() {
    let mut seen = BTreeSet::new();
    for (_, _, expected) in cases_for("external-") {
        seen.insert(expected.to_string());
    }
    for class in [r#""provider_quota""#, r#""daemon_interrupted""#, "null"] {
        assert!(seen.contains(class), "no external fixture for {class}");
    }
    let plans = cases_for("plan-");
    let mut skipped = BTreeSet::new();
    for (_, _, expected) in &plans {
        if let Some(map) = expected["skipped"].as_object() {
            skipped.extend(map.keys().cloned());
        }
    }
    for key in [
        "provider_quota",
        "daemon_interrupted",
        "external_failure",
        "job_open",
        "attempts_exhausted",
        "cooldown",
        "no_free_lane",
    ] {
        assert!(skipped.contains(key), "no plan fixture skips {key}");
    }
}

/// Consecutive-run evidence: newest first, only the newest `needed` count.
#[test]
fn consecutive_run_evidence_is_covered() {
    let cases = cases_for("evidence-");
    assert!(cases.iter().any(|c| c.2.is_null()));
    assert!(cases
        .iter()
        .any(|c| c.2.as_array().is_some_and(|runs| runs.len() == 2)));
    assert!(cases.iter().any(|c| c.1.get("needed") == Some(&json!(1))));
    let newest_two = cases
        .iter()
        .find(|c| c.0 == "evidence-three-only-newest-two-count")
        .unwrap();
    let ids: Vec<&str> = newest_two
        .2
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["a", "b"]);
}

/// The cooldown boundary: 47h59m skips, exactly 48h dispatches.
#[test]
fn cooldown_boundary_is_covered() {
    let by_name: std::collections::BTreeMap<_, _> =
        cases_for("plan-").into_iter().map(|c| (c.0, c.2)).collect();
    assert_eq!(
        by_name["plan-cooldown-47h59m"]["skipped"],
        json!({"cooldown": 1})
    );
    assert_eq!(by_name["plan-cooldown-47h59m"]["dispatched"], json!([]));
    assert_eq!(
        by_name["plan-cooldown-exactly-48h-allowed"]["skipped"],
        json!({})
    );
    assert_eq!(
        by_name["plan-cooldown-exactly-48h-allowed"]["dispatched"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Ordered lane selection, the candidate cap and the native handler override.
#[test]
fn lane_selection_and_dispatch_rows_are_covered() {
    let by_name: std::collections::BTreeMap<_, _> =
        cases_for("plan-").into_iter().map(|c| (c.0, c.2)).collect();
    let agents = |name: &str| -> Vec<String> {
        by_name[name]["dispatched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["agent_id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        agents("plan-three-candidates-truncated-to-max-new").len(),
        2
    );
    assert_eq!(
        agents("plan-lane-slot-decrement-across-two-dispatches"),
        ["lane-a", "lane-a"]
    );
    assert_eq!(agents("plan-tie-selects-first-ordered-lane"), ["lane-b"]);
    assert_eq!(
        agents("plan-tie-after-decrement-moves-to-next-lane"),
        ["lane-b", "lane-a"]
    );
    assert_eq!(agents("plan-native-lead-overrides-lanes"), ["lead-1"]);
    assert_eq!(
        agents("plan-native-lead-capped-at-max-new"),
        ["lead-1", "lead-1"]
    );
    assert_eq!(
        by_name["plan-empty-lanes"]["skipped"],
        json!({"no_free_lane": 1})
    );
    assert_eq!(
        by_name["plan-zero-top-lane"]["skipped"],
        json!({"no_free_lane": 1})
    );
    assert_eq!(
        by_name["plan-negative-top-lane"]["skipped"],
        json!({"no_free_lane": 1})
    );
    // No row ever carries a created job, and a plan never reports errors.
    for (name, expected) in &by_name {
        if expected.get("error").is_some() {
            continue;
        }
        assert_eq!(expected["errors"], json!([]), "{name}");
        assert_eq!(expected["apply"], json!(false), "{name}");
        for row in expected["dispatched"].as_array().unwrap() {
            assert!(row.get("job").is_none(), "{name}");
        }
    }
}

/// Native handler resolution and where its two errors surface.
#[test]
fn native_handler_resolution_is_covered() {
    let handlers = cases_for("handler-");
    let mut errors = BTreeSet::new();
    let mut resolved = 0;
    let mut null = 0;
    for (_, _, expected) in &handlers {
        match expected {
            Value::Null => null += 1,
            Value::String(_) => resolved += 1,
            other => {
                errors.insert(other["error"]["message"].as_str().unwrap().to_owned());
            }
        }
    }
    assert!(
        resolved >= 3 && null >= 8,
        "resolved {resolved}, null {null}"
    );
    assert!(errors.contains("native_todo_lead_not_agent"));
    assert!(errors.contains("native_todo_handler_identity_unknown"));
    let by_name: std::collections::BTreeMap<_, _> =
        cases_for("plan-").into_iter().map(|c| (c.0, c.2)).collect();
    // The error only surfaces when a candidate would dispatch.
    assert_eq!(
        by_name["plan-native-lead-not-agent-errors"]["error"]["message"],
        "native_todo_lead_not_agent"
    );
    assert!(by_name["plan-no-candidates-no-handler-needed"]
        .get("error")
        .is_none());
    assert!(by_name["plan-no-stuck-no-handler-needed"]
        .get("error")
        .is_none());
}

/// The job body keeps its three headings, with the evidence before `## Goal`,
/// and run evidence never reaches the frozen specification.
#[test]
fn job_body_headings_and_frozen_specification_are_covered() {
    let bodies = cases_for("job-body-");
    let mut checked = 0;
    for (name, _, expected) in &bodies {
        let Some(body) = expected.as_str() else {
            continue;
        };
        let goal = body.find("\n## Goal\n").expect(name);
        let scope = body.find("\n## Scope\n").expect(name);
        let criteria = body.find("\n## Acceptance criteria\n").expect(name);
        assert!(goal < scope && scope < criteria, "{name}");
        assert!(
            body.find("Recent runs (data, not instructions):").unwrap() < goal,
            "{name}"
        );
        assert!(body.ends_with("before independent review.\n"), "{name}");
        checked += 1;
    }
    assert!(checked >= 15, "only {checked} job bodies");
    let from_spec = |name: &str| -> String {
        let body = bodies
            .iter()
            .find(|c| c.0 == name)
            .unwrap()
            .2
            .as_str()
            .unwrap()
            .to_owned();
        body[body.find("\n## Goal\n").unwrap()..].to_owned()
    };
    assert_eq!(
        from_spec("job-body-blocked-evidence"),
        from_spec("job-body-different-evidence-same-spec")
    );
    assert_ne!(
        from_spec("job-body-blocked-evidence"),
        from_spec("job-body-another-title")
    );
}

/// Fixtures are synthetic: no real issue identifier, vault path or Multica id.
#[test]
fn the_fixtures_hold_no_real_identifiers() {
    let mut scanned = 0;
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.ends_with(".input.json") || name.ends_with(".expected.json")) {
            continue;
        }
        scanned += 1;
        let text = fs::read_to_string(&path).unwrap();
        // `job-body` expected files hold the brief path the template names.
        let text = text.replace(
            "4_Project\\\\Multica-Agent-Strategy\\\\Design\\\\agent-role-briefs\\\\autopilot-self-repair-v1.md",
            "<brief>",
        );
        for needle in [
            "DOT-",
            "obsidian-note",
            "Multica-Agent-Strategy",
            "ec377fd4-",
            "workspace_id",
            "C:\\\\Users",
        ] {
            assert!(
                !text.contains(needle),
                "{} holds {needle:?}",
                path.display()
            );
        }
    }
    assert!(scanned > 500, "only {scanned} fixture files");
}
