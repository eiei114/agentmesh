//! `autopilot_common.py`, ported: managed-repair scope blockers and issue signatures.
//!
//! The same-`scope` collision check decides whether a managed repair may be
//! promoted to `todo`, assigned or started, so it is the riskiest dispatch
//! decision in the vault. This crate is the deterministic core of that
//! decision: it takes the already-loaded issue rows and a completed-runs
//! lookup as request data and never calls the Multica CLI.
//!
//! Python stays the authority. `managed_repair_apply_scope_reason` — the I/O
//! shell that pages `todo`/`in_progress`/`in_review` and calls `issue runs`
//! through a `runner` — stays in the vault; the request carries the rows and
//! the completed-runs answers it would have produced. See the crate README for
//! every boundary of the port.

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use agentmesh_ops_repo_identity::same_repo_url_value;
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// A blocked row, borrowed from the request's `active_issues`.
pub type IssueRef<'a> = &'a Value;

/// Statuses that mean a worker is still live, in the Python set's order.
const ACTIVE_RUN_STATUSES: [&str; 5] =
    ["running", "queued", "pending", "in_progress", "dispatched"];

/// Metadata flags that make a row protected, in the Python tuple's order.
const PROTECTED_FLAGS: [&str; 8] = [
    "production_allowed",
    "release_allowed",
    "requires_human_approval",
    "human_review_required",
    "risk_confirmation_required",
    "risk_selected",
    "breaking_change",
    "security_sensitive",
];

/// `managed-review-fix:` — the dedupe-key prefix of every managed repair.
const REPAIR_KEY_PREFIX: &str = "managed-review-fix:";

/// The literal the PR URL search starts at.
const PR_URL_MARKER: &str = "github.com/";

/// The `pull` path segment between the repository name and the PR number.
const PULL_SEGMENT: &str = "pull/";

/// Python truthiness: `None`, `False`, `0`, `""` and an empty container are false.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python's argument-less `str.strip()`: `char::is_whitespace` plus the four
/// ASCII information separators Python also treats as whitespace.
fn strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

/// `str(number)`: integers keep their spelling, integral floats keep their `.0`.
fn py_number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    match number.as_f64() {
        Some(value) if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e16 => {
            format!("{value:.1}")
        }
        Some(value) => value.to_string(),
        None => number.to_string(),
    }
}

/// Python `str(value)` for a metadata scalar.
///
/// A JSON list or object would need Python's container `repr`, which this crate
/// does not approximate: such a request is rejected instead of silently
/// producing a different signature or a different sort key.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) => Ok(py_number_text(number)),
        Value::String(text) => Ok(text.clone()),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(
            "a value Python formats with str() must be a string, number, boolean or null",
        )),
    }
}

/// `str(metadata(issue, key, "") or "")`.
fn metadata_text(issue: &Map<String, Value>, key: &str) -> Result<String, OpsError> {
    let value = metadata(issue, key, Value::String(String::new()));
    if is_truthy(&value) {
        py_str(&value)
    } else {
        Ok(String::new())
    }
}

/// `metadata(issue, key) == text`, without Python's numeric/boolean coercions.
fn metadata_is(issue: &Map<String, Value>, key: &str, text: &str) -> bool {
    metadata(issue, key, Value::Null).as_str() == Some(text)
}

/// `metadata(issue, "work_owner") in {"ai", "multica"}`.
fn is_agent_owned(issue: &Map<String, Value>) -> bool {
    matches!(
        metadata(issue, "work_owner", Value::Null).as_str(),
        Some("ai" | "multica")
    )
}

/// `issue.get("assignee_type") != "member"`: a missing key is not a member.
fn is_member(issue: &Map<String, Value>) -> bool {
    issue.get("assignee_type").and_then(Value::as_str) == Some("member")
}

/// `blocked_reason`/`waiting_on`, or any protected flag spelled `"true"`.
///
/// The flag check runs through `str()` and `lower()`, so a stored `true` and the
/// strings `"true"`/`"TRUE"` all protect the row while `"1"` does not.
fn protected(issue: &Map<String, Value>) -> Result<bool, OpsError> {
    if is_truthy(&metadata(issue, "waiting_on", Value::Null))
        || is_truthy(&metadata(issue, "blocked_reason", Value::Null))
    {
        return Ok(true);
    }
    for flag in PROTECTED_FLAGS {
        let value = metadata(issue, flag, Value::String(String::new()));
        if py_str(&value)?.to_lowercase() == "true" {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Dedupe signatures for active-scope collision checks.
///
/// `same_scope_key` wins outright: when it is present the `family_scope`
/// fallback is not emitted, which is what keeps two weeks of the same weekly
/// task from deduping against each other. `source_issue_id` then `pr_url` are
/// appended in that order, and `pr_url` is stripped like Python's `str.strip()`.
pub fn issue_signatures(issue: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    let mut signatures = Vec::new();
    let same_scope_key = metadata(issue, "same_scope_key", Value::Null);
    if is_truthy(&same_scope_key) {
        signatures.push(format!("same_scope_key:{}", py_str(&same_scope_key)?));
    } else {
        let family = metadata(issue, "scheduled_task_family", Value::Null);
        let scope = metadata(issue, "scheduled_task_scope", Value::Null);
        if is_truthy(&family) && is_truthy(&scope) {
            signatures.push(format!(
                "family_scope:{}::{}",
                py_str(&family)?,
                py_str(&scope)?
            ));
        }
    }
    let source_issue_id = metadata(issue, "source_issue_id", Value::Null);
    if is_truthy(&source_issue_id) {
        signatures.push(format!("source_issue_id:{}", py_str(&source_issue_id)?));
    }
    let pr_url = metadata(issue, "pr_url", Value::Null);
    if is_truthy(&pr_url) {
        signatures.push(format!("pr_url:{}", strip(&py_str(&pr_url)?)));
    }
    Ok(signatures)
}

/// `re.search(r"github\.com/([^/]+)/([^/]+)/pull/(\d+)")`, as `(owner, name, number)`.
///
/// The search is unanchored, so a link embedded in prose matches, and it is
/// case-sensitive, so `GitHub.com` does not. The owner and name groups are
/// greedy `[^/]+` runs: each must end at the `/` the pattern requires, so both
/// are exactly the maximal non-slash run and there is no shorter spelling to
/// backtrack to.
#[must_use]
pub fn parse_pr_url(url: &str) -> Option<(String, String, u32)> {
    let mut search = url;
    loop {
        let at = search.find(PR_URL_MARKER)?;
        let tail = search.get(at + PR_URL_MARKER.len()..)?;
        if let Some(parsed) = parse_pull_path(tail) {
            return Some(parsed);
        }
        // Python retries the next start position, so continue after this marker.
        search = tail;
    }
}

/// The `/owner/name/pull/<number>` tail after the `github.com/` marker.
fn parse_pull_path(rest: &str) -> Option<(String, String, u32)> {
    let (owner, rest) = split_segment(rest)?;
    let (name, rest) = split_segment(rest)?;
    let digits = rest.strip_prefix(PULL_SEGMENT)?;
    let end = digits
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let number = digits.get(..end)?.parse::<u32>().ok()?;
    Some((owner.to_owned(), name.to_owned(), number))
}

/// One `[^/]+/` group: the maximal non-slash run and the text after its slash.
fn split_segment(text: &str) -> Option<(&str, &str)> {
    // The index of an ASCII `/` is always a char boundary of `text`.
    let end = text.find('/')?;
    if end == 0 {
        return None;
    }
    Some((&text[..end], &text[end + 1..]))
}

/// `_same_pr_url(a, b)`: equal after canonicalizing a renamed repository.
///
/// Python delegates to `repo_identity.canonical_github_url`, already ported as
/// `agentmesh-ops-repo-identity`; this crate calls that port instead of copying
/// the rename table, so the trailing `.git` and case rules cannot drift. A
/// non-string side is never canonicalized, exactly as in Python.
#[must_use]
pub fn same_pr_url(a: &Value, b: &Value) -> bool {
    same_repo_url_value(a, b)
}

/// Did the worker's latest run complete?
///
/// Rows come from `runs` or `items` (a present-but-`null` key is not the same
/// as a missing one), every member must be an object, and any still-live status
/// answers `false` before the latest row is considered. The latest row is the
/// one with the greatest `started_at`, then `created_at`, then `""` as text;
/// a tie keeps the first row, as Python's `max` does.
pub fn worker_runs_completed(raw: &Value) -> Result<bool, OpsError> {
    let rows = match raw {
        Value::Object(map) => map.get("runs").or_else(|| map.get("items")),
        other => Some(other),
    };
    let Some(rows) = rows.and_then(Value::as_array) else {
        return Ok(false);
    };
    if rows.is_empty() {
        return Ok(false);
    }
    let mut objects = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(object) = row.as_object() else {
            return Ok(false);
        };
        objects.push(object);
    }
    if objects.iter().any(|row| {
        row.get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| ACTIVE_RUN_STATUSES.contains(&status))
    }) {
        return Ok(false);
    }
    let mut latest: Option<(&Map<String, Value>, String)> = None;
    for row in &objects {
        let key = run_sort_text(row)?;
        let wins = latest.as_ref().is_none_or(|(_, current)| key > *current);
        if wins {
            latest = Some((row, key));
        }
    }
    let Some((row, _)) = latest else {
        return Ok(false);
    };
    Ok(row.get("status").and_then(Value::as_str) == Some("completed"))
}

/// `str(r.get("started_at") or r.get("created_at") or "")`, as the sort key.
fn run_sort_text(row: &Map<String, Value>) -> Result<String, OpsError> {
    for key in ["started_at", "created_at"] {
        if let Some(value) = row.get(key) {
            if is_truthy(value) {
                return py_str(value);
            }
        }
    }
    Ok(String::new())
}

/// `str(other.get("identifier") or other.get("id"))`: the completed-lookup key.
fn completed_ref(row: &Map<String, Value>) -> Result<String, OpsError> {
    let chosen = match row.get("identifier") {
        Some(identifier) if is_truthy(identifier) => Some(identifier),
        _ => row.get("id"),
    };
    match chosen {
        Some(value) => py_str(value),
        None => Ok("None".to_owned()),
    }
}

/// The active rows this managed repair must wait behind, in input order.
///
/// A completed parent-PR repair is a review waiter, not a live writer, so two
/// exemptions apply: the parent issue itself while it waits in `in_review` on
/// the same project and PR, and a distinct revision of the same source and PR
/// (a different `dedupe_key`, same prefix). Both need the repair's own
/// eligibility, a non-protected peer, and a completed worker run the
/// `completed` map confirms. Everything else that shares a signature blocks;
/// this is never a `protected`-only filter.
pub fn managed_repair_scope_blockers<'a>(
    issue: &Map<String, Value>,
    active_issues: &'a [Value],
    completed: &Map<String, Value>,
) -> Result<Vec<IssueRef<'a>>, OpsError> {
    let signatures = issue_signatures(issue)?;
    let source = metadata_text(issue, "source_issue_id")?;
    let key = metadata_text(issue, "dedupe_key")?;
    let url = metadata_text(issue, "source_pr_url")?;
    let prefix = format!("{REPAIR_KEY_PREFIX}{source}:");
    let project = issue.get("project_id");
    let source_value = Value::String(source.clone());
    let url_value = Value::String(url.clone());
    let eligible = !source.is_empty()
        && source_value != *issue.get("id").unwrap_or(&Value::Null)
        && key.starts_with(&prefix)
        && metadata_is(issue, "task_kind", "review_fix")
        && is_agent_owned(issue)
        && !is_member(issue)
        && parse_pr_url(&url).is_some()
        && !protected(issue)?;

    let mut blockers = Vec::new();
    for other in active_issues {
        let object = other.as_object().ok_or_else(|| {
            OpsError::invalid_request("each active_issues row must be a JSON object")
        })?;
        if other.get("id") == issue.get("id") {
            continue;
        }
        let peer_signatures = issue_signatures(object)?;
        if !signatures.iter().any(|sig| peer_signatures.contains(sig)) {
            continue;
        }
        let old_key = metadata_text(object, "dedupe_key")?;
        // Keep Python's short-circuit order: a peer is only asked for its
        // protection and its runs once the cheaper tests pass.
        let in_review = || other.get("status").and_then(Value::as_str) == Some("in_review");
        let same_project = || project.is_some_and(is_truthy) && other.get("project_id") == project;
        let runs_completed = |row: &Map<String, Value>| -> Result<bool, OpsError> {
            Ok(completed.get(&completed_ref(row)?).is_some_and(is_truthy))
        };
        let parent_waiter = eligible
            && other.get("id").is_some_and(|id| *id == source_value)
            && in_review()
            && same_project()
            && same_pr_url(&metadata(object, "pr_url", Value::Null), &url_value)
            && is_agent_owned(object)
            && !is_member(object)
            && !protected(object)?
            && runs_completed(object)?;
        let distinct_revision = eligible
            && in_review()
            && same_project()
            && metadata(object, "source_issue_id", Value::Null) == source_value
            && same_pr_url(&metadata(object, "source_pr_url", Value::Null), &url_value)
            && metadata_is(object, "task_kind", "review_fix")
            && is_agent_owned(object)
            && !is_member(object)
            && !protected(object)?
            && old_key.starts_with(&prefix)
            && old_key != key
            && runs_completed(object)?;
        if !parent_waiter && !distinct_revision {
            blockers.push(other);
        }
    }
    Ok(blockers)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    IssueSignatures {
        issue: Map<String, Value>,
    },
    ParsePrUrl {
        url: String,
    },
    SamePrUrl {
        a: Value,
        b: Value,
    },
    WorkerRunsCompleted {
        raw: Value,
    },
    ManagedRepairScopeBlockers {
        issue: Map<String, Value>,
        active_issues: Vec<Value>,
        completed: Map<String, Value>,
    },
}

/// Handle one stdio request: `op` names the Python function, the remaining
/// fields carry its arguments under the Python parameter names.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request: Request = serde_json::from_value(request).map_err(|_| {
        OpsError::invalid_request("invalid managed-repair-scope operation or arguments")
    })?;
    Ok(match request {
        Request::IssueSignatures { issue } => json!(issue_signatures(&issue)?),
        Request::ParsePrUrl { url } => match parse_pr_url(&url) {
            Some((owner, name, number)) => json!([owner, name, number]),
            None => Value::Null,
        },
        Request::SamePrUrl { a, b } => json!(same_pr_url(&a, &b)),
        Request::WorkerRunsCompleted { raw } => json!(worker_runs_completed(&raw)?),
        Request::ManagedRepairScopeBlockers {
            issue,
            active_issues,
            completed,
        } => {
            let blockers = managed_repair_scope_blockers(&issue, &active_issues, &completed)?;
            Value::Array(blockers.into_iter().cloned().collect())
        }
    })
}
