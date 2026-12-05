//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` names the Python cases these requests reuse and the
//! exact command behind every input and expected file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use agentmesh_ops_portfolio_week_supersede::{
    collect_superseded_weekly_portfolio_actions, compare_iso_weeks, handle_request, parse_iso_week,
    parse_portfolio_same_scope_key, portfolio_week_and_scope, PORTFOLIO_CLEANUP_FAMILY,
};
use serde_json::{json, Map, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("fixtures should load")
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-portfolio-week-supersede"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn issue(metadata: Value) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("metadata".to_owned(), metadata);
    object
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), handle_request).expect("every case must match Python");
    assert_eq!(count, cases().len());
    assert_eq!(count, 39);
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_a_malformed_request_with_exit_two() {
    for text in [
        "not json",
        "[]",
        "{}",
        r#"{"op":7}"#,
        r#"{"op":"supersede_everything"}"#,
        // An empty array is falsy, so Python reads it as "" and it is a valid
        // (non-matching) week; only a non-empty one is not a scalar.
        r#"{"op":"parse_iso_week","week":[1]}"#,
        r#"{"op":"portfolio_week_and_scope"}"#,
        r#"{"op":"portfolio_week_and_scope","issue":[]}"#,
        r#"{"op":"portfolio_week_and_scope","issue":{"metadata":{"scheduled_task_family":"weekly-portfolio-maintenance","scheduled_task_scope":"scope-a","seed_week":["2026-W32"]}}}"#,
        r#"{"op":"compare_iso_weeks","left":"2026-W32"}"#,
        r#"{"op":"collect_superseded_weekly_portfolio_actions","issues":{}}"#,
        r#"{"op":"collect_superseded_weekly_portfolio_actions","issues":[]}"#,
        r#"{"op":"collect_superseded_weekly_portfolio_actions","issues":[7],"now":"2026-08-22T09:30:00+09:00"}"#,
    ] {
        let output = stdio(text.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{text}: {output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{text}"
        );
    }
}

/// A literal string comparison says `2026-W3` is older; the rule says equal.
#[test]
fn unparseable_week_is_equal_never_older() {
    assert!(parse_iso_week("2026-W3").is_none());
    assert_eq!(compare_iso_weeks("2026-W3", "2026-W34"), 0);
    assert_eq!(compare_iso_weeks("2026-W34", "2026-W3"), 0);
    assert_eq!(compare_iso_weeks("2026-W32", "2026-W34"), -1);
    assert_eq!(compare_iso_weeks("2026-W34", "2026-W32"), 1);
    assert_eq!(compare_iso_weeks("2026-W34", "2026-W34"), 0);
    assert_eq!(parse_iso_week(" 2026-W32 "), Some((2026, 32)));
}

/// The key needs exactly three non-empty colon-free parts and a real week.
#[test]
fn same_scope_key_shape() {
    assert_eq!(
        parse_portfolio_same_scope_key(" weekly-portfolio-maintenance:scope-a:2026-W32 "),
        Some((
            "weekly-portfolio-maintenance".to_owned(),
            "scope-a".to_owned(),
            "2026-W32".to_owned()
        ))
    );
    // The family itself is not checked here.
    assert_eq!(
        parse_portfolio_same_scope_key("other-family:scope-a:2026-W01"),
        Some((
            "other-family".to_owned(),
            "scope-a".to_owned(),
            "2026-W01".to_owned()
        ))
    );
    for key in [
        "a:b:scope-a:2026-W01",
        ":scope-a:2026-W01",
        "weekly-portfolio-maintenance::2026-W01",
        "weekly-portfolio-maintenance:scope-a",
        "weekly-portfolio-maintenance:scope-a:2026-W3",
        // The key is trimmed as a whole, never per part.
        "weekly-portfolio-maintenance:scope-a: 2026-W01",
        "",
    ] {
        assert_eq!(parse_portfolio_same_scope_key(key), None, "{key:?}");
    }
}

/// Explicit `scheduled_task_scope`/`seed_week` win over the key's own parts.
#[test]
fn explicit_metadata_wins_over_the_key() {
    let explicit = issue(json!({
        "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
        "scheduled_task_scope": "scope-b",
        "seed_week": "2026-W31",
        "same_scope_key": format!("{PORTFOLIO_CLEANUP_FAMILY}:scope-a:2026-W30"),
    }));
    assert_eq!(
        portfolio_week_and_scope(&explicit).unwrap(),
        Some(("scope-b".to_owned(), "2026-W31".to_owned()))
    );
    // Only the key: both parts fall back to it.
    let from_key = issue(json!({
        "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
        "same_scope_key": format!("{PORTFOLIO_CLEANUP_FAMILY}:scope-a:2026-W30"),
    }));
    assert_eq!(
        portfolio_week_and_scope(&from_key).unwrap(),
        Some(("scope-a".to_owned(), "2026-W30".to_owned()))
    );
    // Another family has no scope at all.
    assert_eq!(
        portfolio_week_and_scope(&issue(json!({
            "scheduled_task_family": "weekly-summary",
            "scheduled_task_scope": "scope-a",
            "seed_week": "2026-W32",
        })))
        .unwrap(),
        None
    );
    // An empty explicit scope is falsy, so the key fills it in.
    assert_eq!(
        portfolio_week_and_scope(&issue(json!({
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "",
            "seed_week": "2026-W32",
            "same_scope_key": format!("{PORTFOLIO_CLEANUP_FAMILY}:scope-a:2026-W30"),
        })))
        .unwrap(),
        Some(("scope-a".to_owned(), "2026-W32".to_owned()))
    );
}

/// A done issue is dropped before grouping and never becomes the latest week.
#[test]
fn terminal_issue_never_sets_the_latest_week() {
    let issues = vec![
        json!({"id": "id-newer", "identifier": "AM-2026W40", "status": "done",
        "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-a",
            "seed_week": "2026-W40",
        }}),
        json!({"id": "id-older", "identifier": "AM-2026W32", "status": "todo",
        "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-a",
            "seed_week": "2026-W32",
        }}),
    ];
    assert!(
        collect_superseded_weekly_portfolio_actions(&issues, "2026-08-22T09:30:00+09:00")
            .unwrap()
            .is_empty()
    );
}

/// The action list is sorted by `issue_key`, and the shape is Python's dict.
#[test]
fn actions_are_sorted_by_issue_key() {
    let issues = vec![
        json!({"id": "id-b", "identifier": "AM-B", "status": "todo", "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-b",
            "seed_week": "2026-W32",
        }}),
        json!({"id": "id-b-latest", "status": "todo", "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-b",
            "seed_week": "2026-W34",
        }}),
        json!({"id": "id-a", "identifier": "AM-A", "status": "backlog", "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-a",
            "seed_week": "2026-W32",
        }}),
        json!({"id": "id-a-latest", "status": "todo", "metadata": {
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-a",
            "seed_week": "2026-W34",
        }}),
    ];
    let actions =
        collect_superseded_weekly_portfolio_actions(&issues, "2026-08-22T09:30:00+09:00").unwrap();
    let keys: Vec<&str> = actions
        .iter()
        .map(|action| action.issue_key.as_str())
        .collect();
    assert_eq!(keys, ["AM-A", "AM-B"]);
    assert_eq!(
        actions[0].to_json(),
        json!({
            "issue_id": "id-a",
            "issue_key": "AM-A",
            "set_status": "done",
            "reason": "superseded_by_newer_week",
            "metadata": {
                "superseded_at": "2026-08-22T09:30:00+09:00",
                "superseded_by_week": "2026-W34",
                "superseded_reason":
                    "older weekly-portfolio-maintenance week 2026-W32 superseded by 2026-W34",
            },
        })
    );
}

/// No fixture carries a real issue key, agent name or vault path.
#[test]
fn fixtures_are_synthetic() {
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".json") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap().to_lowercase();
        for needle in [
            "dot-",
            "henshusha",
            "pi-spine",
            "4_project",
            "multica-agent-strategy",
        ] {
            assert!(
                !text.contains(needle),
                "{} must stay synthetic: {needle}",
                path.display()
            );
        }
    }
}
