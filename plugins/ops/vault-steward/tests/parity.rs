use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_FAILED};
use agentmesh_ops_vault_steward::{
    format_integrate_failure, handle_request, list_conflicted_paths, normalize_repo_path,
    push_deferred_reason, validate_repo_path, validate_worktree_scope,
};
use serde_json::{json, Map, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn library_matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle_request).expect("Python parity cases must match");
    assert!(count >= 6, "expected coverage for all result scenarios");
}

#[test]
fn stdio_matches_every_python_fixture() {
    for case in load_parity_cases(&testdata()).expect("Python parity fixtures must load") {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-vault-steward"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("stdio binary must start");
        serde_json::to_writer(child.stdin.take().expect("stdin is piped"), &case.input)
            .expect("fixture must serialize");
        let output = child.wait_with_output().expect("stdio binary must finish");
        if case.expected.pointer("/error/kind").is_some() {
            // A refused vault decision is a handled failure: exit 1 and a stderr
            // message, still with the one JSON document on stdout.
            assert_eq!(
                output.status.code(),
                Some(i32::from(EXIT_FAILED)),
                "case {}: {output:?}",
                case.name
            );
            assert!(!output.stderr.is_empty(), "case {}", case.name);
        } else {
            assert_eq!(output.status.code(), Some(0), "case {}", case.name);
            assert!(output.stderr.is_empty(), "case {}", case.name);
        }
        let actual: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("stdout must be one JSON document");
        assert_eq!(actual, case.expected, "case {}", case.name);
    }
}

/// Every operation the crate ports is reachable from a fixture.
#[test]
fn every_operation_has_a_fixture() {
    let mut operations: Vec<String> = load_parity_cases(&testdata())
        .expect("Python parity fixtures must load")
        .iter()
        .map(|case| {
            case.input
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("build_result")
                .to_owned()
        })
        .collect();
    operations.sort();
    operations.dedup();
    assert_eq!(
        operations,
        [
            "build_result",
            "format_integrate_failure",
            "list_conflicted_paths",
            "normalize_repo_path",
            "push_deferred_reason",
            "validate_repo_path",
            "validate_worktree_scope",
        ]
    );
}

/// The named Python case `test_validate_repo_path_rejects_escape`.
#[test]
fn validate_repo_path_rejects_escape() {
    assert_eq!(
        validate_repo_path("/synthetic/vault", "4_Project/note.md").as_deref(),
        Ok("4_Project/note.md")
    );
    assert!(validate_repo_path("/synthetic/vault", "../outside.md").is_err());
}

/// The named Python case `test_refuses_unscoped_runs_and_runtime_paths`.
#[test]
fn refuses_unscoped_runs_and_runtime_paths() {
    let message = validate_worktree_scope(None).expect_err("an absent scope is refused");
    assert!(message.message.contains("exact --path"), "{message}");
    let agents = ["AGENTS.md".to_owned()];
    let refused = validate_worktree_scope(Some(&agents)).expect_err("a runtime path is refused");
    assert!(
        refused.message.contains("runtime or excluded path"),
        "{refused}"
    );
}

/// The named Python case
/// `test_rebase_conflict_message_records_that_automatic_rebase_was_aborted`.
#[test]
fn rebase_conflict_message_records_that_automatic_rebase_was_aborted() {
    let message = format_integrate_failure("conflict", &["note.md".to_owned()], true);
    assert!(message.contains("automatic rebase aborted"), "{message}");
    assert!(message.contains("note.md"), "{message}");
}

/// Python's `build_result` is still the request without an `op`.
#[test]
fn a_request_without_op_is_the_result_shaper() {
    let implicit = json!({
        "root": "VAULT_PLACEHOLDER",
        "branch": "main",
        "plans": [],
        "excluded": [],
        "commits": [],
        "pushed": false,
        "push_target": "",
        "skipped_reason": "",
        "trigger": "",
        "dry_run": true,
        "conflicted_paths": null,
        "agents_md_sanitize": null,
        "skipped_buckets": null,
    });
    let mut explicit = implicit.clone();
    explicit["op"] = json!("build_result");
    assert_eq!(
        handle_request(implicit).expect("the result shaper accepts the request"),
        handle_request(explicit).expect("the named result shaper accepts the request")
    );
}

/// An unknown or non-text `op` is a rejected request, never a result.
#[test]
fn unknown_and_non_text_ops_are_rejected() {
    for request in [
        json!({"op": "no_such_operation"}),
        json!({"op": 7}),
        json!({"op": null, "root": "placeholder"}),
        json!([]),
    ] {
        let error = handle_request(request).expect_err("the request is rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}

/// Wrong-typed arguments are rejected instead of being coerced.
#[test]
fn wrong_typed_arguments_are_rejected() {
    for request in [
        json!({"op": "normalize_repo_path", "path": 7}),
        json!({"op": "validate_repo_path", "root": "/synthetic/vault"}),
        json!({"op": "validate_worktree_scope", "scope": "AGENTS.md"}),
        json!({"op": "validate_worktree_scope", "scope": [7]}),
        json!({"op": "list_conflicted_paths"}),
        json!({"op": "push_deferred_reason", "now": "2026-07-15T00:00:00+00:00",
               "state": "not an object"}),
        json!({"op": "push_deferred_reason", "now": "2026-07-15T00:00:00+00:00",
               "guard_hours": "6"}),
        json!({"op": "push_deferred_reason", "state": {"last_push_iso": 7},
               "guard_hours": 6, "now": "2026-07-15T00:00:00+00:00"}),
        json!({"op": "push_deferred_reason",
               "state": {"last_push_iso": "2026-07-15T00:00:00+00:00"},
               "guard_hours": 6, "now": "not-a-timestamp"}),
        json!({"op": "format_integrate_failure", "detail": "x", "rebase_aborted": "yes"}),
        json!({"op": "format_integrate_failure", "detail": "x", "conflicted": "note.md"}),
    ] {
        let error = handle_request(request.clone()).expect_err("the request is rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

/// A non-positive guard decides without reading the state at all, and so does
/// a state with no timestamp: Python never reaches the clock either way.
#[test]
fn a_short_circuited_guard_never_reads_the_clock() {
    let unparseable = json!({"last_push_iso": "not-a-timestamp"});
    assert_eq!(
        push_deferred_reason(
            unparseable.as_object().expect("the state is an object"),
            0.0,
            "not-a-timestamp"
        ),
        Ok(None)
    );
    let empty = json!({});
    assert_eq!(
        push_deferred_reason(
            empty.as_object().expect("the state is an object"),
            6.0,
            "not-a-timestamp"
        ),
        Ok(None)
    );
}

/// Porcelain text Python cannot be handed: empty, short and near-miss lines.
#[test]
fn porcelain_parsing_covers_the_lines_python_never_prints() {
    assert!(list_conflicted_paths("").is_empty());
    assert!(list_conflicted_paths("U\nUU\nUU \n  \n").is_empty());
    assert!(list_conflicted_paths(" M a.txt\n?? b.txt\nAD c.txt\nDA d.txt\n").is_empty());
    assert_eq!(
        list_conflicted_paths("UU a.txt\r\nAA b.txt\r\nDD c.txt\r\nAU d.txt\r\n"),
        ["a.txt", "b.txt", "c.txt", "d.txt"]
    );
}

/// A guard spelled like Python's `%g` keeps its exact text.
#[test]
fn guard_hours_are_spelled_like_python() {
    let state: Map<String, Value> = serde_json::from_value(json!({
        "last_push_iso": "2026-07-15T00:00:00+00:00",
    }))
    .expect("the state is an object");
    for (guard, spelling) in [
        (6.0, "6"),
        (1.5, "1.5"),
        (0.25, "0.25"),
        (12.0, "12"),
        (1e-5, "1e-05"),
        (1_000_000.0, "1e+06"),
        (123_456.0, "123456"),
        (1_234_567.0, "1.23457e+06"),
    ] {
        let reason = push_deferred_reason(&state, guard, "2026-07-15T00:00:00+00:00")
            .expect("the instant is ISO-8601")
            .expect("a zero age is inside every positive guard");
        assert!(
            reason.contains(&format!("last push 0m ago within {spelling}h guard")),
            "{guard} → {reason}"
        );
    }
}

/// The posix spelling comes from the same helper the result shaper uses.
#[test]
fn normalization_only_touches_backslashes() {
    assert_eq!(
        normalize_repo_path(r"notes\daily\note.md"),
        "notes/daily/note.md"
    );
    assert_eq!(normalize_repo_path("./notes//note.md"), "./notes//note.md");
}
