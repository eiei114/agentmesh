//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python
//! tests this slice reuses, plus the synthetic cases those tests imply but do
//! not reach.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use agentmesh_ops_managed_repair_scope::{
    handle, issue_signatures, managed_repair_scope_blockers, parse_pr_url, same_pr_url,
    worker_runs_completed,
};
use serde_json::{json, Map, Value};

const SOURCE_ID: &str = "synthetic-parent";
const PR_URL: &str = "https://github.com/synthetic-owner/synthetic-repo/pull/11";

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("fixtures should load")
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-managed-repair-scope"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

/// One managed-repair row, shaped like `repair()` in the Python test.
fn repair(id: &str) -> Value {
    json!({
        "id": id,
        "identifier": id,
        "status": "backlog",
        "project_id": "synthetic-project",
        "created_at": "2026-01-11T01:00:00Z",
        "metadata": {
            "work_owner": "ai",
            "task_kind": "review_fix",
            "source_issue_id": SOURCE_ID,
            "source_pr_url": PR_URL,
            "dedupe_key": format!("managed-review-fix:{SOURCE_ID}:{id}"),
        },
    })
}

/// The older, still-reviewing revision of the same parent PR.
fn old() -> Value {
    let mut row = repair("repair-old");
    row["status"] = json!("in_review");
    row["created_at"] = json!("2026-01-10T01:00:00Z");
    row
}

/// A looked-up row with one metadata key replaced.
fn with_metadata(row: &Value, key: &str, value: Value) -> Value {
    let mut clone = row.clone();
    clone["metadata"][key] = value;
    clone
}

/// The completed-runs lookup the request carries.
fn lookup(pairs: &[(&str, bool)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, flag)| ((*key).to_owned(), Value::Bool(*flag)))
        .collect()
}

fn blocked(issue: &Value, active: &[Value], completed: &Map<String, Value>) -> Vec<String> {
    managed_repair_scope_blockers(&object(issue), active, completed)
        .expect("blockers")
        .into_iter()
        .map(|row| row["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn completed_runs(status: &str) -> Value {
    json!({ "runs": [{ "status": status }] })
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), handle).expect("managed-repair-scope cases should match");
    assert_eq!(count, cases().len());
    assert!(count >= 80, "every Python test group plus synthetics");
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
fn binary_rejects_invalid_requests() {
    for text in [
        "not json",
        "[]",
        "{}",
        r#"{"op":"issue_signatures"}"#,
        r#"{"op":"issue_signatures","issue":null}"#,
        r#"{"op":"issue_signatures","issue":{"metadata":{"same_scope_key":["a"]}}}"#,
        r#"{"op":"parse_pr_url"}"#,
        r#"{"op":"parse_pr_url","url":7}"#,
        r#"{"op":"worker_runs_completed"}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{}}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{},"active_issues":{}}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{},"active_issues":[5],"completed":{}}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{},"active_issues":[],"completed":[]}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{"id":"i","metadata":{"source_pr_url":["x"]}},"active_issues":[],"completed":{}}"#,
        r#"{"op":"managed_repair_scope_blockers","issue":{"id":"i","metadata":{"dedupe_key":{"a":1}}},"active_issues":[],"completed":{}}"#,
        r#"{"op":"classify_everything"}"#,
    ] {
        let output = stdio(text.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{text}: {output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{text}"
        );
        assert!(
            !document
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .contains("C:\\"),
            "{text}"
        );
    }
}

/// Port of `test_completed_older_revision_no_longer_holds_writer_lock`.
#[test]
fn completed_older_revision_no_longer_holds_writer_lock() {
    let new = repair("repair-new");
    let completed = lookup(&[("repair-old", true)]);
    assert!(blocked(&new, &[old()], &completed).is_empty());
}

/// Port of `test_active_or_failed_or_unknown_worker_retains_lock`.
#[test]
fn active_or_failed_or_unknown_worker_retains_lock() {
    let new = repair("repair-new");
    for status in ["running", "queued", "pending", "failed", "cancelled"] {
        let flag = worker_runs_completed(&completed_runs(status)).unwrap();
        assert!(!flag, "{status}");
        let completed = lookup(&[("repair-old", flag)]);
        assert_eq!(
            blocked(&new, &[old()], &completed),
            ["repair-old"],
            "{status}"
        );
    }
    let unknown = worker_runs_completed(&json!([{ "status": null }])).unwrap();
    assert!(!unknown);
    assert_eq!(
        blocked(&new, &[old()], &lookup(&[("repair-old", unknown)])),
        ["repair-old"]
    );
    assert!(!worker_runs_completed(&json!([])).unwrap());
    assert!(!worker_runs_completed(&json!({ "runs": [] })).unwrap());
    // A row the request does not answer reads as an unknown worker, not as done.
    assert_eq!(blocked(&new, &[old()], &lookup(&[])), ["repair-old"]);
}

/// Port of `test_old_completed_run_does_not_mask_new_active_run`.
#[test]
fn old_completed_run_does_not_mask_new_active_run() {
    let rows = json!([{ "status": "completed" }, { "status": "running" }]);
    assert!(!worker_runs_completed(&rows).unwrap());
}

/// Port of `test_same_revision_duplicate_still_blocks`.
#[test]
fn same_revision_duplicate_still_blocks() {
    let new = repair("repair-new");
    let peer = with_metadata(&old(), "dedupe_key", new["metadata"]["dedupe_key"].clone());
    assert_eq!(
        blocked(&new, &[peer], &lookup(&[("repair-old", true)])),
        ["repair-old"]
    );
}

/// Port of `test_creation_order_is_not_worker_liveness`.
#[test]
fn creation_order_is_not_worker_liveness() {
    let new = repair("repair-new");
    let mut peer = old();
    peer["created_at"] = json!("2026-01-12T00:00:00Z");
    assert!(blocked(&new, &[peer], &lookup(&[("repair-old", true)])).is_empty());
}

/// Port of `test_unrelated_project_pr_owner_and_contract_cannot_use_exception`.
#[test]
fn unrelated_project_pr_owner_and_contract_cannot_use_exception() {
    let new = repair("repair-new");
    let completed = lookup(&[("repair-old", true)]);
    for (key, value) in [
        ("project_id", json!("other-project")),
        ("status", json!("todo")),
        ("assignee_type", json!("member")),
    ] {
        let mut peer = old();
        peer[key] = value;
        assert_eq!(blocked(&new, &[peer], &completed), ["repair-old"], "{key}");
    }
    for (key, value) in [
        ("source_pr_url", json!(format!("{PR_URL}0"))),
        ("work_owner", json!("human")),
        ("dedupe_key", json!("blocked-recovery:repair-old")),
    ] {
        let peer = with_metadata(&old(), key, value);
        assert_eq!(blocked(&new, &[peer], &completed), ["repair-old"], "{key}");
    }
}

/// Port of `test_protected_completed_peer_retains_scope_lock`.
#[test]
fn protected_completed_peer_retains_scope_lock() {
    let new = repair("repair-new");
    let completed = lookup(&[("repair-old", true)]);
    for flag in [
        "release_allowed",
        "production_allowed",
        "human_review_required",
        "security_sensitive",
    ] {
        let peer = with_metadata(&old(), flag, json!(true));
        assert_eq!(blocked(&new, &[peer], &completed), ["repair-old"], "{flag}");
    }
    // The flag check reads `str(value).lower() == "true"`, so a stored string
    // protects the row and a stored `"false"` does not.
    let spelled = with_metadata(&old(), "breaking_change", json!("TRUE"));
    assert_eq!(blocked(&new, &[spelled], &completed), ["repair-old"]);
    let not_set = with_metadata(&old(), "breaking_change", json!("false"));
    assert!(blocked(&new, &[not_set], &completed).is_empty());
}

/// Port of `test_ordinary_tasks_never_get_repair_exception`.
#[test]
fn ordinary_tasks_never_get_repair_exception() {
    let new = with_metadata(&repair("repair-new"), "task_kind", json!("implementation"));
    assert_eq!(
        blocked(&new, &[old()], &lookup(&[("repair-old", true)])),
        ["repair-old"]
    );
}

/// Port of `test_parent_waiting_for_its_repair_is_not_itself_an_active_writer`.
#[test]
fn parent_waiting_for_its_repair_is_not_itself_an_active_writer() {
    let mut new = repair("repair-new");
    new["metadata"]["pr_url"] = json!(PR_URL);
    let parent = json!({
        "id": SOURCE_ID,
        "identifier": SOURCE_ID,
        "status": "in_review",
        "project_id": "synthetic-project",
        "metadata": { "work_owner": "ai", "pr_url": PR_URL },
    });
    assert!(blocked(
        &new,
        std::slice::from_ref(&parent),
        &lookup(&[(SOURCE_ID, true)])
    )
    .is_empty());
    assert_eq!(
        blocked(
            &new,
            std::slice::from_ref(&parent),
            &lookup(&[(SOURCE_ID, false)])
        ),
        [SOURCE_ID]
    );
    for (key, value) in [
        ("work_owner", json!("human")),
        ("release_allowed", json!(true)),
        ("pr_url", json!(format!("{PR_URL}0"))),
    ] {
        let mut changed = parent.clone();
        changed["metadata"][key] = value;
        // Force a collision even when the parent PR pointer changed.
        changed["metadata"]["source_issue_id"] = json!(SOURCE_ID);
        assert_eq!(
            blocked(
                &new,
                std::slice::from_ref(&changed),
                &lookup(&[(SOURCE_ID, true)])
            ),
            [SOURCE_ID],
            "{key}"
        );
    }
}

/// Port of `test_apply_rechecks_running_peer`: the running peer's lookup answer
/// keeps the lock, which is what makes the apply shell return
/// `current_same_scope_active`.
#[test]
fn apply_rechecks_running_peer() {
    let new = repair("repair-new");
    let running = worker_runs_completed(&json!([{ "status": "running" }])).unwrap();
    assert_eq!(
        blocked(&new, &[old()], &lookup(&[("repair-old", running)])),
        ["repair-old"]
    );
}

/// Port of `test_weekly_maintenance_uses_same_scope_key_only`.
#[test]
fn weekly_maintenance_uses_same_scope_key_only() {
    let row = json!({ "metadata": {
        "scheduled_task_family": "weekly-fixture-family",
        "scheduled_task_scope": "synthetic-scope",
        "same_scope_key": "weekly-fixture-family:synthetic-scope:2026-W32",
    }});
    assert_eq!(
        issue_signatures(&object(&row)).unwrap(),
        ["same_scope_key:weekly-fixture-family:synthetic-scope:2026-W32"]
    );
}

/// Port of `test_weekly_maintenance_weeks_do_not_deadlock_each_other`.
#[test]
fn weekly_maintenance_weeks_do_not_deadlock_each_other() {
    let rows: Vec<Value> = (32..=34)
        .map(|week| {
            json!({ "metadata": {
                "scheduled_task_family": "weekly-fixture-family",
                "scheduled_task_scope": "synthetic-scope",
                "same_scope_key": format!("weekly-fixture-family:synthetic-scope:2026-W{week}"),
            }})
        })
        .collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for row in &rows {
        for signature in issue_signatures(&object(row)).unwrap() {
            *counts.entry(signature).or_default() += 1;
        }
    }
    for row in &rows {
        assert!(!should_skip_for_same_scope(row, &counts));
    }
}

/// Port of `test_same_scope_key_still_blocks_duplicates`.
#[test]
fn same_scope_key_still_blocks_duplicates() {
    let row = json!({ "metadata": { "same_scope_key": "scope-a" } });
    let signatures = issue_signatures(&object(&row)).unwrap();
    assert_eq!(signatures, ["same_scope_key:scope-a"]);
    let counts = BTreeMap::from([("same_scope_key:scope-a".to_owned(), 2)]);
    assert!(should_skip_for_same_scope(&row, &counts));
}

/// Port of `test_family_scope_fallback_without_same_scope_key`.
#[test]
fn family_scope_fallback_without_same_scope_key() {
    let row = json!({ "metadata": {
        "scheduled_task_family": "weekly-fixture-family",
        "scheduled_task_scope": "synthetic-scope",
    }});
    assert_eq!(
        issue_signatures(&object(&row)).unwrap(),
        ["family_scope:weekly-fixture-family::synthetic-scope"]
    );
}

fn should_skip_for_same_scope(issue: &Value, counts: &BTreeMap<String, usize>) -> bool {
    issue_signatures(&object(issue))
        .unwrap()
        .iter()
        .any(|signature| counts.get(signature).is_some_and(|count| *count > 1))
}

#[test]
fn parse_pr_url_keeps_the_accepted_shapes() {
    let parsed: fn(&str) -> Option<(String, String, u32)> = parse_pr_url;
    assert_eq!(
        parsed(PR_URL),
        Some((
            "synthetic-owner".to_owned(),
            "synthetic-repo".to_owned(),
            11
        ))
    );
    assert_eq!(
        parsed("see github.com/synthetic-owner/synthetic-repo/pull/7/files for details"),
        Some(("synthetic-owner".to_owned(), "synthetic-repo".to_owned(), 7))
    );
    // `re.search` is unanchored but case-sensitive, and the path after the
    // repository name is fixed: `.git` stays in the name group.
    assert_eq!(
        parsed("https://github.com/synthetic-owner/synthetic-repo.git/pull/14"),
        Some((
            "synthetic-owner".to_owned(),
            "synthetic-repo.git".to_owned(),
            14
        ))
    );
    for rejected in [
        "",
        "github.com/synthetic-owner/synthetic-repo/issues/1",
        "git@github.com:synthetic-owner/synthetic-repo/pull/7",
        "https://GitHub.com/synthetic-owner/synthetic-repo/pull/7",
        "https://github.com/synthetic-owner/synthetic-repo/tree/x/pull/7",
        "https://github.com/synthetic-owner//pull/7",
        // A number that does not fit `u32` fails closed: Python's `int()` has no
        // such limit, and nothing produces a 20-digit PR number.
        "https://github.com/synthetic-owner/synthetic-repo/pull/99999999999",
        // Python's `\d` also accepts non-ASCII decimal digits; this port reads
        // ASCII digits only, the same documented boundary as the other ports.
        "https://github.com/synthetic-owner/synthetic-repo/pull/٣",
    ] {
        assert_eq!(parsed(rejected), None, "{rejected}");
    }
}

#[test]
fn same_pr_url_pins_which_spellings_compare_equal() {
    let url = json!(PR_URL);
    assert!(same_pr_url(&url, &url));
    // Only a renamed repository compares equal. Host case, a trailing slash and
    // a `.git` suffix are preserved as given by `canonical_github_url`.
    for other in [
        format!("{PR_URL}0"),
        format!("{PR_URL}/"),
        PR_URL.replace("github.com", "GitHub.com"),
        PR_URL.replace("synthetic-repo", "synthetic-repo.git"),
    ] {
        assert!(!same_pr_url(&url, &json!(other)), "{other}");
    }
    // The rename table maps the old slug, case-insensitively, and keeps `.git`.
    assert!(same_pr_url(
        &json!("https://github.com/eiei114/agentmesh-private/pull/7"),
        &json!("https://github.com/eiei114/agentmesh/pull/7"),
    ));
    assert!(same_pr_url(
        &json!("https://github.com/EIEI114/AGENTMESH-PRIVATE/pull/7"),
        &json!("https://github.com/eiei114/agentmesh/pull/7"),
    ));
    assert!(same_pr_url(
        &json!("https://github.com/eiei114/agentmesh-private.git/pull/7"),
        &json!("https://github.com/eiei114/agentmesh.git/pull/7"),
    ));
    assert!(!same_pr_url(
        &json!("https://github.com/eiei114/agentmesh-private.git/pull/7"),
        &json!("https://github.com/eiei114/agentmesh/pull/7"),
    ));
    // A side that is not a string is never canonicalized.
    assert!(!same_pr_url(&Value::Null, &url));
    assert!(same_pr_url(&Value::Null, &Value::Null));
}

#[test]
fn worker_runs_completed_reads_the_latest_row() {
    // A present-but-null `runs` is not the same as a missing one.
    assert!(!worker_runs_completed(&json!({ "runs": null })).unwrap());
    assert!(worker_runs_completed(&json!({ "items": [{ "status": "completed" }] })).unwrap());
    // The sort key falls back to `created_at`, then to `""`.
    assert!(worker_runs_completed(&json!({ "runs": [
        { "status": "failed", "created_at": "2026-01-10T02:00:00Z" },
        { "status": "completed", "created_at": "2026-01-10T03:00:00Z" },
    ]}))
    .unwrap());
    // `max` keeps the first maximal row.
    assert!(!worker_runs_completed(&json!({ "runs": [
        { "status": "failed", "started_at": "2026-01-10T02:00:00Z" },
        { "status": "completed", "started_at": "2026-01-10T02:00:00Z" },
    ]}))
    .unwrap());
    // Every member must be an object.
    assert!(!worker_runs_completed(&json!([{ "status": "completed" }, 5])).unwrap());
}

#[test]
fn blockers_follow_input_order_and_never_filter_by_protected_alone() {
    let new = repair("repair-new");
    let mut first = old();
    first["metadata"]["work_owner"] = json!("human");
    let mut second = first.clone();
    second["id"] = json!("repair-b");
    second["identifier"] = json!("repair-b");
    let active = [first, second];
    assert_eq!(
        blocked(
            &new,
            &active,
            &lookup(&[("repair-old", true), ("repair-b", true)])
        ),
        ["repair-old", "repair-b"]
    );
}
