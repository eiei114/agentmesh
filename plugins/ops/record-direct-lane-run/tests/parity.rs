use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases =
        agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_record_direct_lane_run::handle)
            .expect("record-direct-lane-run cases should match Python output");
    assert!(
        cases >= 130,
        "expected coverage for every operation, found {cases} cases"
    );
}

fn cases_of(op: &str) -> Vec<agentmesh_ops_kit::ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata())
        .expect("fixtures should load")
        .into_iter()
        .filter(|case| case.input["op"] == op)
        .collect()
}

fn is_error(case: &agentmesh_ops_kit::ParityCase, message: &str) -> bool {
    case.expected["error"]["kind"] == "failed" && case.expected["error"]["message"] == message
}

#[test]
fn fixtures_cover_every_operation() {
    for op in [
        "build_direct_lane_event",
        "month_key",
        "build_agentmesh_record_input",
        "merge_app_line_into_event",
        "parse_frontmatter",
        "update_frontmatter_scalars",
        "append_body_note",
        "patch_source_issue",
    ] {
        assert!(!cases_of(op).is_empty(), "no fixture for {op}");
    }
}

#[test]
fn event_fixtures_pin_the_allowlist_and_note_format() {
    let cases = cases_of("build_direct_lane_event");
    let shape = cases
        .iter()
        .find(|case| case.name == "event-shape-allowlisted")
        .expect("allowlist fixture");
    let mut keys: Vec<&str> = shape
        .expected
        .as_object()
        .expect("event object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "controller",
            "event_type",
            "feedback_code",
            "feedback_note",
            "feedback_version",
            "lane",
            "pr_url",
            "project_key",
            "repo",
            "result_type",
            "run_source",
            "scope_key",
            "session_file",
            "source_issue",
            "ts",
        ]
    );
    assert!(
        cases.iter().any(|case| case.expected["feedback_note"]
            == "direct-session-lane result=split_required repo=demo-repo \
                source_issue=Issues/01-demo.md scope=demo-repo:02 \
                pr=https://example.test/pr/3 needs split"),
        "no fixture with every note part in order"
    );
    for code in [
        "direct_lane_done",
        "direct_lane_split_required",
        "direct_lane_blocked",
    ] {
        assert!(
            cases
                .iter()
                .any(|case| case.expected["feedback_code"] == code),
            "no event fixture for {code}"
        );
    }
    assert!(
        cases.iter().any(|case| is_error(
            case,
            "result must be one of ('done', 'split_required', 'blocked'): 'shipped'"
        )),
        "no invalid result fixture"
    );
    assert!(
        cases.iter().any(|case| is_error(
            case,
            "result must be one of ('done', 'split_required', 'blocked'): \"it's\""
        )),
        "no Python repr quoting fixture"
    );
}

#[test]
fn app_input_fixtures_pin_the_tool_neutral_shape() {
    let cases = cases_of("build_agentmesh_record_input");
    let full = cases
        .iter()
        .find(|case| case.name == "app-input-tool-neutral")
        .expect("full fixture");
    assert_eq!(
        full.expected,
        json!({
            "schema_version": "lane-run-ledger-input.v0",
            "operation": "record",
            "record": {
                "ts": "2026-08-22T10:00:00+09:00",
                "result": "done",
                "scope_key": "demo:01",
                "pr_url": "https://example.test/pr/1",
                "session_ref": "C:/tmp/s1.jsonl",
                "note": "ok"
            }
        })
    );
    assert!(
        cases.iter().any(|case| case.input["result"] == "shipped"
            && case.expected["record"]["result"] == "shipped"),
        "the App input builder must not validate result"
    );
}

#[test]
fn merge_fixtures_pin_precedence_and_errors() {
    let cases = cases_of("merge_app_line_into_event");
    let merged = cases
        .iter()
        .find(|case| case.name == "merge-event-overwrites-line-keys")
        .expect("overwrite fixture");
    assert_eq!(merged.expected["repo"], "demo-repo");
    assert_eq!(merged.expected["extra"], "kept");
    assert_eq!(merged.expected["ledger_schema"], "lane-run-ledger-input.v0");
    let null_kept = cases
        .iter()
        .find(|case| case.name == "merge-line-null-ledger-schema-kept")
        .expect("null ledger_schema fixture");
    assert_eq!(null_kept.expected["ledger_schema"], Value::Null);
    for message in [
        "agentmesh payload.line missing or invalid",
        "agentmesh payload result_type disagrees with vault event",
    ] {
        assert!(
            cases.iter().any(|case| is_error(case, message)),
            "no merge fixture for {message}"
        );
    }
}

#[test]
fn frontmatter_fixtures_pin_the_quirks() {
    let parse = cases_of("parse_frontmatter");
    for message in ["missing YAML frontmatter", "unterminated YAML frontmatter"] {
        assert!(
            parse.iter().any(|case| is_error(case, message)),
            "no parse fixture for {message}"
        );
    }
    let empty_block = parse
        .iter()
        .find(|case| case.name == "frontmatter-parse-empty-block-unterminated")
        .expect("empty block fixture");
    assert!(is_error(empty_block, "unterminated YAML frontmatter"));
    let colons = parse
        .iter()
        .find(|case| case.name == "frontmatter-parse-value-with-colons")
        .expect("colon fixture");
    assert_eq!(
        colons.expected["metadata"]["url"],
        "https://example.test:8080/a:b"
    );

    let update = cases_of("update_frontmatter_scalars");
    let first_only = update
        .iter()
        .find(|case| case.name == "frontmatter-update-duplicate-existing-key-only-first-replaced")
        .expect("duplicate key fixture");
    assert_eq!(
        first_only.expected["text"],
        "---\nwork_owner: direct-session\nother: 1\nwork_owner: second\n---\nbody\n"
    );
}

#[test]
fn body_note_fixtures_pin_insertion_and_the_original_crlf_return() {
    let cases = cases_of("append_body_note");
    let idempotent = cases
        .iter()
        .find(|case| case.name == "body-note-idempotent-original-crlf-returned")
        .expect("crlf idempotent fixture");
    assert_eq!(idempotent.expected["text"], idempotent.input["text"]);
    assert!(idempotent.input["text"]
        .as_str()
        .is_some_and(|text| text.contains("\r\n")));
    let archive = cases
        .iter()
        .find(|case| case.name == "body-note-notes-archive-substring-matches")
        .expect("archive fixture");
    assert_eq!(
        archive.expected["text"],
        "# T\n\n## Notes\n\n- Direct Session Lane run: result=done; at=2026-08-22T10:00:00+09:00. archive\n\nold\n"
    );
}

#[test]
fn patch_fixtures_pin_the_work_owner_guard_and_note_text() {
    let cases = cases_of("patch_source_issue");
    let stamped = cases
        .iter()
        .find(|case| case.name == "patch-stamps-metadata-and-note")
        .expect("stamp fixture");
    assert_eq!(stamped.expected["changed"], true);
    let text = stamped.expected["text"].as_str().expect("text");
    assert!(text.contains("work_owner: direct-session\n"));
    assert!(text.contains("implementation_lane: direct-session\n"));
    assert!(text.contains("direct_run_result: done\n"));
    assert!(text.contains("direct_run_at: 2026-08-22\n"));
    assert!(text.ends_with(
        "- Direct Session Lane run: result=done; at=2026-08-22T10:00:00+09:00; \
         session=C:/tmp/s1.jsonl; pr=https://example.test/pr/1.\n"
    ));
    let unchanged = cases
        .iter()
        .find(|case| case.name == "patch-second-application-unchanged")
        .expect("idempotent fixture");
    assert_eq!(unchanged.expected["changed"], false);
    assert_eq!(unchanged.expected["text"], unchanged.input["text"]);
    assert!(
        cases.iter().any(|case| is_error(
            case,
            "work_owner='human' conflicts with direct-session stamping"
        )),
        "no work_owner conflict fixture"
    );
}

#[test]
fn month_key_fixtures_cover_normal_short_and_empty() {
    let cases = cases_of("month_key");
    for (ts_text, month) in [
        ("2026-08-22T10:00:00+09:00", "2026-08"),
        ("2026", "2026"),
        ("", ""),
    ] {
        assert!(
            cases
                .iter()
                .any(|case| case.input["ts_text"] == ts_text && case.expected["month_key"] == month),
            "no month_key fixture for {ts_text:?}"
        );
    }
}

#[test]
fn merge_rejects_a_line_that_is_not_an_object() {
    // Python raises an uncaught AttributeError here; the port fails with the
    // same message as an invalid line (documented boundary).
    for line in ["[1, 2]", "\"text\"", "null", "5"] {
        let error = agentmesh_ops_record_direct_lane_run::handle(json!({
            "op": "merge_app_line_into_event",
            "event": { "result_type": "done" },
            "payload": { "line": line },
        }))
        .expect_err("a non-object line should fail");
        assert_eq!(error.kind.as_str(), "failed");
        assert_eq!(error.message, "agentmesh payload.line missing or invalid");
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let ts = "2026-08-22T10:00:00+09:00";
    for request in [
        Value::Null,
        json!([]),
        json!({ "repo": "r" }),
        json!({ "op": 1 }),
        json!({ "op": "unknown" }),
        json!({ "op": "build_direct_lane_event" }),
        json!({ "op": "build_direct_lane_event", "repo": "r", "source_issue": "s", "result": "done" }),
        json!({ "op": "build_direct_lane_event", "repo": "r", "source_issue": "s", "result": "done", "ts": "" }),
        json!({ "op": "build_direct_lane_event", "repo": "r", "source_issue": "s", "result": "done", "ts": 5 }),
        json!({ "op": "build_direct_lane_event", "repo": "r", "source_issue": "s", "result": "done", "ts": ts, "note": 3 }),
        json!({ "op": "build_direct_lane_event", "repo": "r", "source_issue": "s", "result": "done", "ts": ts, "scope_key": [] }),
        json!({ "op": "build_direct_lane_event", "repo": 1, "source_issue": "s", "result": "done", "ts": ts }),
        json!({ "op": "month_key" }),
        json!({ "op": "month_key", "ts_text": 1 }),
        json!({ "op": "build_agentmesh_record_input", "result": "done" }),
        json!({ "op": "build_agentmesh_record_input", "result": "done", "ts": "" }),
        json!({ "op": "build_agentmesh_record_input", "result": "done", "ts": ts, "pr_url": 1 }),
        json!({ "op": "merge_app_line_into_event", "event": [], "payload": {} }),
        json!({ "op": "merge_app_line_into_event", "event": {} }),
        json!({ "op": "merge_app_line_into_event", "event": {}, "payload": "x" }),
        json!({ "op": "parse_frontmatter" }),
        json!({ "op": "parse_frontmatter", "text": 1 }),
        json!({ "op": "update_frontmatter_scalars", "text": "---\n---\n" }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": {} }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": ["a"] }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": [["a"]] }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": [["a", 1]] }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": [["a", "b", "c"]] }),
        json!({ "op": "update_frontmatter_scalars", "text": "x", "updates": [[1, "b"]] }),
        json!({ "op": "append_body_note", "text": "x" }),
        json!({ "op": "append_body_note", "note_line": "x" }),
        json!({ "op": "patch_source_issue", "text": "x", "result": "done" }),
        json!({ "op": "patch_source_issue", "text": "x", "result": "done", "ts": "" }),
        json!({ "op": "patch_source_issue", "text": "x", "result": 1, "ts": ts }),
        json!({ "op": "patch_source_issue", "text": "x", "result": "done", "ts": ts, "pr_url": 1 }),
    ] {
        let error = agentmesh_ops_record_direct_lane_run::handle(request.clone())
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
