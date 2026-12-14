//! Read-only managed review/merge predicates ported from the vault's
//! `4_Project/Multica-Agent-Strategy/Scripts/run-managed-review-delivery.py`.
//!
//! This slice only classifies evidence the caller already loaded: a check
//! rollup, a GitHub PR view, repair-child metadata, native run rows and the
//! delivery permissions on the issue. Nothing here reads GitHub, Multica or the
//! filesystem, writes metadata, closes an issue, merges a PR or publishes
//! anything. `snapshot()`, `request_fix()`, `close_verified()`,
//! `apply_metadata_with_eviction()`, the run loop and `main()` stay with the
//! Python controller, which remains the authority.
//!
//! The metadata byte-budget planners (`metadata_eviction_plan`,
//! `fit_evidence_to_byte_budget`, `shrink_review_evidence`) are pure plans over
//! a metadata map the caller supplies. They return what the caller should
//! delete, write or halve; the caller performs every write and re-reads native
//! metadata itself.
//!
//! Every reason string is Python's exact text. A Python `ValueError` becomes a
//! kit `failed` error with the same message, so a caller sees the same reason.

use std::collections::BTreeSet;

use agentmesh_ops_kit::OpsError;
use agentmesh_ops_resume_review_repairs::{metadata, parse_stamp, safety_reason};
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// Native metadata key cap per issue (`autopilot_common.METADATA_KEY_LIMIT`).
const METADATA_KEY_LIMIT: usize = 50;

/// Native metadata byte cap with the controller's 256-byte margin
/// (`METADATA_BYTE_BUDGET = 8192 - 256`).
pub const METADATA_BYTE_BUDGET: usize = 8192 - 256;

/// Fewest characters of evidence that still count as meaningful.
pub const MIN_EVIDENCE_CHARS: usize = 120;

/// The only free-text key the budget planners ever trim.
const EVIDENCE_KEY: &str = "delivery_review_evidence";

/// Provenance keys that are only meaningful before a source is verified Done,
/// in Python's eviction order (`EVICTABLE_AFTER_VERIFICATION`). An unknown key
/// is never evicted.
pub const EVICTABLE_AFTER_VERIFICATION: [&str; 19] = [
    "review_slot_reservation_kind",
    "review_slot_reservation_source",
    "review_slot_reserved_at",
    "review_slot_reserved_date_jst",
    "promoted_by",
    "promoted_from_backlog_at",
    "promotion_reason",
    "feedback_last_event_at",
    "feedback_last_feedback_code",
    "feedback_last_result_type",
    "feedback_last_route_selected",
    "feedback_last_summary",
    "feedback_same_scope_key",
    "review_handoff_checked_at",
    "review_handoff_quality",
    "review_handoff_repair_needed",
    "review_handoff_repair_reason",
    "review_handoff_pr_head_sha",
    "delivery_review_contexts",
];

mod repo_identity;

pub use repo_identity::{canonical_github_url, canonical_repo_slug};

/// Run statuses that mean a worker is still active.
const ACTIVE_RUN_STATUSES: [&str; 4] = ["running", "queued", "in_progress", "pending"];

/// Run statuses Python treats as finished worker history.
const TERMINAL_RUN_STATUSES: [&str; 7] = [
    "completed",
    "failed",
    "cancelled",
    "canceled",
    "aborted",
    "error",
    "timed_out",
];

/// Conclusions that still mean a check is running.
const PENDING_CONCLUSIONS: [&str; 4] = ["PENDING", "EXPECTED", "QUEUED", "IN_PROGRESS"];

/// Conclusions that mean a check failed.
const FAILED_CONCLUSIONS: [&str; 6] = [
    "FAILURE",
    "ERROR",
    "CANCELLED",
    "TIMED_OUT",
    "ACTION_REQUIRED",
    "STALE",
];

/// Reasons that ordinary agent repair may fix without a human QA handoff.
const REPAIRABLE_REASONS: [&str; 14] = [
    "no_linked_pr",
    "no_checks",
    "no_successful_checks",
    "checks_failed",
    "unresolved_review_threads",
    "merge_conflict",
    "sdk_smoke_head_mismatch",
    "sdk_report_unavailable",
    "sdk_report_wrong_versions",
    "sdk_report_schema_missing",
    "sdk_runtime_errors",
    "sdk_report_behavior_contract_missing",
    "sdk_report_cases_invalid",
    "sdk_report_duplicate_cases",
];

/// Metadata key of a consumed publication receipt (`_published.RECEIPT_KEY`).
const CONSUMED_RECEIPT_KEY: &str = "consumed_publication_receipt_sha256";

/// One request on stdin. The `op` names the Python function; every other field
/// is that function's argument, already loaded by the caller.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    ChecksReason {
        rollup: Value,
    },
    PrReason {
        view: Map<String, Value>,
    },
    RepairableReason {
        reason: Value,
    },
    RepoAndNumber {
        url: String,
        owners: Vec<String>,
    },
    RepairChildRevision {
        child: Value,
    },
    RepairChildSupersededNeverRan {
        child: Value,
        runs: Vec<Value>,
        current_heads: Vec<Value>,
    },
    RepairChildSupersededTerminal {
        child: Value,
        runs: Vec<Value>,
        current_heads: Vec<Value>,
    },
    RepairChildLocksRevision {
        child: Value,
        runs: Vec<Value>,
        current_heads: Vec<Value>,
    },
    CompletedWorker {
        runs: Vec<Value>,
        #[serde(default)]
        issue: Value,
    },
    IdleNoActionRepair {
        child: Value,
        runs: Vec<Value>,
        source: Value,
    },
    PublicationHoldReason {
        issue: Value,
        #[serde(default)]
        head: Option<String>,
    },
    ReviewOnly {
        issue: Value,
    },
    ReviewPublicationReason {
        issue: Value,
        #[serde(default)]
        head: Option<String>,
    },
    DeliveryGuardReason {
        issue: Value,
        #[serde(default)]
        prs: Vec<Value>,
        #[serde(default)]
        closing_only: bool,
        #[serde(default)]
        published_receipt_guard: Option<PublishedReceiptGuard>,
    },
    MetadataEvictionPlan {
        issue_metadata: Map<String, Value>,
        updates: Map<String, Value>,
    },
    FitEvidenceToByteBudget {
        #[serde(default)]
        current: Map<String, Value>,
        updates: Map<String, Value>,
        #[serde(default)]
        byte_budget: Option<usize>,
    },
    ShrinkReviewEvidence {
        updates: Map<String, Value>,
        #[serde(default)]
        written: Vec<String>,
        #[serde(default)]
        exc: String,
    },
}

/// The answers the published-source receipt checks give the delivery guard.
///
/// Python imports `published-source-reconciliation` here. That module reads the
/// registry receipt file and the append-only delivery ledger, so this crate
/// takes its two read-only answers as an input flag instead: whether
/// `_published.all_merged(prs)` held, and the reason
/// `_published.guard_reason(issue, prs, ROOT, STATE_DIR)` returned. The receipt
/// key itself is still read from the issue, exactly as Python reads it.
#[derive(Debug, Deserialize)]
pub struct PublishedReceiptGuard {
    #[serde(default)]
    pub all_merged: bool,
    #[serde(default)]
    pub guard_reason: Option<String>,
}

/// Dispatch one request, returning the same JSON value as the Python function.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request: Request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid managed review delivery request shape"))?;
    match request {
        Request::ChecksReason { rollup } => Ok(json!(checks_reason(&rollup))),
        Request::PrReason { view } => Ok(json!(pr_reason(&view))),
        Request::RepairableReason { reason } => Ok(json!(repairable_reason(&reason))),
        Request::RepoAndNumber { url, owners } => {
            let (repo, number) = repo_and_number(&url, &owners)?;
            Ok(json!([repo, number]))
        }
        Request::RepairChildRevision { child } => Ok(json!(repair_child_revision(&child))),
        Request::RepairChildSupersededNeverRan {
            child,
            runs,
            current_heads,
        } => Ok(json!(repair_child_superseded_never_ran(
            &child,
            &runs,
            &current_heads
        ))),
        Request::RepairChildSupersededTerminal {
            child,
            runs,
            current_heads,
        } => Ok(json!(repair_child_superseded_terminal(
            &child,
            &runs,
            &current_heads
        ))),
        Request::RepairChildLocksRevision {
            child,
            runs,
            current_heads,
        } => Ok(json!(repair_child_locks_revision(
            &child,
            &runs,
            &current_heads
        ))),
        Request::CompletedWorker { runs, issue } => Ok(json!(completed_worker(&runs, &issue))),
        Request::IdleNoActionRepair {
            child,
            runs,
            source,
        } => Ok(json!(idle_no_action_repair(&child, &runs, &source))),
        Request::PublicationHoldReason { issue, head } => {
            Ok(json!(publication_hold_reason(&issue, head.as_deref())))
        }
        Request::ReviewOnly { issue } => Ok(json!(review_only(&issue))),
        Request::ReviewPublicationReason { issue, head } => {
            Ok(json!(review_publication_reason(&issue, head.as_deref())))
        }
        Request::DeliveryGuardReason {
            issue,
            prs,
            closing_only,
            published_receipt_guard,
        } => Ok(json!(delivery_guard_reason(
            &issue,
            &prs,
            closing_only,
            published_receipt_guard.as_ref()
        ))),
        Request::MetadataEvictionPlan {
            issue_metadata,
            updates,
        } => {
            let evict = metadata_eviction_plan(&issue_metadata, &updates)?;
            let keep: Vec<&String> = issue_metadata
                .keys()
                .filter(|key| !evict.contains(*key))
                .collect();
            Ok(json!({ "evict": evict, "keep": keep }))
        }
        Request::FitEvidenceToByteBudget {
            current,
            updates,
            byte_budget,
        } => Ok(Value::Object(fit_evidence_to_byte_budget(
            &current,
            &updates,
            byte_budget.unwrap_or(METADATA_BYTE_BUDGET),
        )?)),
        Request::ShrinkReviewEvidence {
            updates,
            written,
            exc,
        } => {
            let (shrunk, updates) = shrink_review_evidence(&updates, &exc);
            let rewrite = shrunk && written.iter().any(|key| key == EVIDENCE_KEY);
            Ok(json!({ "shrunk": shrunk, "updates": updates, "rewrite_evidence": rewrite }))
        }
    }
}

/// Which allowlisted provenance keys to free so `updates` can be written.
///
/// Only keys in [`EVICTABLE_AFTER_VERIFICATION`], only up to the exact
/// shortfall against the 50-key cap, and never a key `updates` itself writes.
/// An insufficient allowlist fails closed with `metadata_eviction_insufficient`.
pub fn metadata_eviction_plan(
    issue_metadata: &Map<String, Value>,
    updates: &Map<String, Value>,
) -> Result<Vec<String>, OpsError> {
    let added = updates
        .keys()
        .filter(|key| !issue_metadata.contains_key(*key))
        .count();
    let mut shortfall = (issue_metadata.len() + added).saturating_sub(METADATA_KEY_LIMIT);
    let mut evicted = Vec::new();
    for key in EVICTABLE_AFTER_VERIFICATION {
        if shortfall == 0 {
            break;
        }
        if issue_metadata.contains_key(key) && !updates.contains_key(key) {
            evicted.push(key.to_owned());
            shortfall -= 1;
        }
    }
    if shortfall > 0 {
        return Err(OpsError::failed("metadata_eviction_insufficient"));
    }
    Ok(evicted)
}

/// Compact UTF-8 size of `{**current, **updates, evidence: text}`, as Python's
/// `json.dumps(..., ensure_ascii=False, separators=(",", ":"))` measures it.
fn merged_size(current: &Map<String, Value>, updates: &Map<String, Value>, text: &str) -> usize {
    let mut merged = current.clone();
    for (key, value) in updates {
        merged.insert(key.clone(), value.clone());
    }
    merged.insert(EVIDENCE_KEY.to_owned(), Value::String(text.to_owned()));
    Value::Object(merged).to_string().len()
}

/// Trim free-text review evidence so the verdict fits the native byte budget.
///
/// Only `delivery_review_evidence` is trimmed; every other update is returned
/// unchanged. Fails closed with `review_metadata_byte_capacity_insufficient`
/// when fewer than [`MIN_EVIDENCE_CHARS`] characters would remain.
pub fn fit_evidence_to_byte_budget(
    current: &Map<String, Value>,
    updates: &Map<String, Value>,
    budget: usize,
) -> Result<Map<String, Value>, OpsError> {
    let Some(Value::String(text)) = updates.get(EVIDENCE_KEY) else {
        return Ok(updates.clone());
    };
    let size = |value: &str| merged_size(current, updates, value);
    let total = size(text);
    if total <= budget {
        return Ok(updates.clone());
    }
    let mut keep = text.len().saturating_sub(total - budget);
    while !text.is_char_boundary(keep) {
        keep -= 1;
    }
    let mut trimmed = text[..keep].to_owned();
    while !trimmed.is_empty() && size(&trimmed) > budget {
        trimmed.pop();
    }
    if trimmed.chars().count() < MIN_EVIDENCE_CHARS {
        return Err(OpsError::failed(
            "review_metadata_byte_capacity_insufficient",
        ));
    }
    let mut fitted = updates.clone();
    fitted.insert(EVIDENCE_KEY.to_owned(), Value::String(trimmed));
    Ok(fitted)
}

/// One halving step after a native 8KB rejection.
///
/// Returns `(false, updates)` unchanged when the error is not the 8KB one, the
/// evidence is missing or not text, or it is already below the floor of
/// `2 * MIN_EVIDENCE_CHARS` characters. Otherwise the first half of the
/// evidence (by characters) replaces it; the verdict keys are never touched.
#[must_use]
pub fn shrink_review_evidence(
    updates: &Map<String, Value>,
    exc: &str,
) -> (bool, Map<String, Value>) {
    let Some(Value::String(text)) = updates.get(EVIDENCE_KEY) else {
        return (false, updates.clone());
    };
    let chars = text.chars().count();
    if !exc.contains("exceeds the 8KB") || chars < 2 * MIN_EVIDENCE_CHARS {
        return (false, updates.clone());
    }
    let half: String = text.chars().take(chars / 2).collect();
    let mut shrunk = updates.clone();
    shrunk.insert(EVIDENCE_KEY.to_owned(), Value::String(half));
    (true, shrunk)
}

/// Why the checks on this PR do not count as a success, or `None` when they do.
///
/// A CodeRabbit check never counts as the successful check that admits a PR.
#[must_use]
pub fn checks_reason(rollup: &Value) -> Option<String> {
    let Value::Array(rows) = rollup else {
        return Some("no_checks".to_owned());
    };
    if rows.is_empty() {
        return Some("no_checks".to_owned());
    }
    let mut successful = 0_usize;
    for row in rows {
        // Python raises on a row that is not a dict; read it as an empty row so
        // the answer stays deterministic and fails closed as `checks_unknown`.
        let empty = Map::new();
        let row = row.as_object().unwrap_or(&empty);
        let conclusion = first_truthy_text(row.get("conclusion"), row.get("state")).to_uppercase();
        let status = value_or_empty(row.get("status")).to_uppercase();
        if !status.is_empty() && status != "COMPLETED" {
            return Some("checks_pending".to_owned());
        }
        if conclusion == "SUCCESS" {
            let name = first_truthy_text(row.get("name"), row.get("context")).to_lowercase();
            if !name.is_empty() && !name.contains("coderabbit") && !name.contains("code rabbit") {
                successful += 1;
            }
        } else if !matches!(conclusion.as_str(), "NEUTRAL" | "SKIPPED") {
            if PENDING_CONCLUSIONS.contains(&conclusion.as_str()) {
                return Some("checks_pending".to_owned());
            }
            return Some(
                if FAILED_CONCLUSIONS.contains(&conclusion.as_str()) {
                    "checks_failed"
                } else {
                    "checks_unknown"
                }
                .to_owned(),
            );
        }
    }
    if successful == 0 {
        Some("no_successful_checks".to_owned())
    } else {
        None
    }
}

/// Why this GitHub PR view is not deliverable, or `None` when it is clean.
#[must_use]
pub fn pr_reason(view: &Map<String, Value>) -> Option<String> {
    if view.get("isDraft").is_some_and(py_truthy) {
        return Some("draft".to_owned());
    }
    if !view
        .get("state")
        .is_some_and(|state| matches!(state.as_str(), Some("OPEN" | "MERGED")))
    {
        return Some("pr_not_open_or_merged".to_owned());
    }
    if let Some(reason) = checks_reason(view.get("statusCheckRollup").unwrap_or(&Value::Null)) {
        return Some(reason);
    }
    if view.get("reviewDecision").is_some_and(|decision| {
        matches!(
            decision.as_str(),
            Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")
        )
    }) {
        return Some("github_review_required".to_owned());
    }
    if view.get("state").and_then(Value::as_str) == Some("OPEN") {
        // A conflicting head is a real, repairable divergence from base. BLOCKED
        // (ruleset/review gate) and UNKNOWN (not yet computed) are not merge
        // conflicts and must not be reported as one.
        if view.get("mergeable").and_then(Value::as_str) == Some("CONFLICTING")
            || view.get("mergeStateStatus").and_then(Value::as_str) == Some("DIRTY")
        {
            return Some("merge_conflict".to_owned());
        }
        if view.get("mergeable").and_then(Value::as_str) != Some("MERGEABLE")
            || matches!(
                view.get("mergeStateStatus").and_then(Value::as_str),
                Some("BLOCKED" | "UNKNOWN")
            )
        {
            return Some("not_mergeable".to_owned());
        }
    }
    None
}

/// Missing routine automation is an agent repair, never a human QA handoff.
#[must_use]
pub fn repairable_reason(reason: &Value) -> bool {
    let Some(reason) = reason.as_str() else {
        return false;
    };
    REPAIRABLE_REASONS.contains(&reason)
        || reason == "checkout_preflight_unverified"
        || reason.starts_with("sdk_case_unverified:")
}

/// The owned `owner/name` and number of a PR URL, or Python's allowlist error.
///
/// `https://github.com/eiei114/pi-example/pull/7` is accepted only when
/// `eiei114` is an allowed owner and every other part of the URL matches.
pub fn repo_and_number(url: &str, owners: &[String]) -> Result<(String, u64), OpsError> {
    let outside = || OpsError::failed("pr_outside_owned_repo_allowlist");
    let (scheme, rest) = match url.find(':') {
        Some(index) if is_url_scheme(&url[..index]) => {
            (url[..index].to_ascii_lowercase(), &url[index + 1..])
        }
        _ => (String::new(), url),
    };
    if scheme != "https" {
        return Err(outside());
    }
    let after_scheme = rest.strip_prefix("//").ok_or_else(outside)?;
    let netloc_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    if &after_scheme[..netloc_end] != "github.com" {
        return Err(outside());
    }
    let path_and_after = &after_scheme[netloc_end..];
    let path_end = path_and_after
        .find(['?', '#'])
        .unwrap_or(path_and_after.len());
    let parts: Vec<&str> = path_and_after[..path_end]
        .trim_matches('/')
        .split('/')
        .collect();
    if parts.len() != 4 || parts[2] != "pull" || !owners.iter().any(|owner| owner == parts[0]) {
        return Err(outside());
    }
    // `isdigit()` then `int()`: only a plain decimal number becomes a number.
    if parts[3].is_empty() || !parts[3].bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(outside());
    }
    let number = parts[3].parse::<u64>().map_err(|_| outside())?;
    Ok((format!("{}/{}", parts[0], parts[1]), number))
}

/// Original revision or the explicit missing-PR handoff category; never a fake SHA.
#[must_use]
pub fn repair_child_revision(child: &Value) -> String {
    let key = metadata(child, "dedupe_key", Value::String(String::new()));
    value_or_empty(Some(&key))
        .strip_prefix("managed-review-fix:")
        .and_then(|tail| tail.split_once(':'))
        .filter(|(source, _)| !source.is_empty())
        .map(|(_, revision)| revision.to_owned())
        .filter(|revision| is_repair_revision(revision))
        .unwrap_or_default()
}

/// Backlog/todo repair for an old PR revision that never executed (dispatch stall).
#[must_use]
pub fn repair_child_superseded_never_ran(
    child: &Value,
    runs: &[Value],
    current_heads: &[Value],
) -> bool {
    if !matches!(
        child.get("status").and_then(Value::as_str),
        Some("backlog" | "todo")
    ) {
        return false;
    }
    if !runs.is_empty() {
        return false;
    }
    let revision = repair_child_revision(child);
    let heads = current_heads
        .iter()
        .map(value_or_empty_of)
        .filter(|head| is_sha(head))
        .collect::<BTreeSet<_>>();
    !heads.is_empty() && is_sha(&revision) && !heads.contains(&revision)
}

/// Blocked duplicate/exhausted repair for a superseded PR revision (dispatch stall).
#[must_use]
pub fn repair_child_superseded_terminal(
    child: &Value,
    runs: &[Value],
    current_heads: &[Value],
) -> bool {
    if child.get("status").and_then(Value::as_str) != Some("blocked") {
        return false;
    }
    let revision = repair_child_revision(child);
    let heads = current_heads
        .iter()
        .map(value_or_empty_of)
        .filter(|head| is_sha(head))
        .collect::<BTreeSet<_>>();
    if heads.is_empty() || !is_sha(&revision) || heads.contains(&revision) {
        return false;
    }
    if runs.is_empty() {
        return true;
    }
    runs.iter().all(is_terminal_run)
}

/// Whether this repair child can still change one of the CURRENT revisions.
///
/// A completed different-revision repair releases (dispatch-stall-repair-v1).
/// A same-head verification-only repair additionally requires artifact URL/SHA
/// bound to its exact latest completed native run. This admits review, never
/// approval or child closure. Unbound/protected/unknown histories stay closed.
/// The caller must also verify source/project/PR identity and full inventories.
#[must_use]
pub fn repair_child_locks_revision(child: &Value, runs: &[Value], current_heads: &[Value]) -> bool {
    if safety_reason(child).is_some_and(|reason| !reason.is_empty())
        || child.get("status").and_then(Value::as_str) != Some("in_review")
    {
        return true;
    }
    let heads = current_heads
        .iter()
        .filter(|head| py_truthy(head))
        .map(value_or_empty_of)
        .collect::<BTreeSet<_>>();
    let revision = repair_child_revision(child);
    if heads.is_empty()
        || heads.iter().any(|head| !is_sha(head))
        || revision.is_empty()
        || runs.is_empty()
    {
        return true;
    }
    if !runs.iter().all(is_terminal_run) {
        return true;
    }
    let Some(stamps) = stamps_of(runs) else {
        return true;
    };
    let latest = newest(&stamps);
    if latest.len() != 1 {
        return true;
    }
    let run = &runs[latest[0]];
    if !completed_worker(std::slice::from_ref(run), child) {
        return true;
    }
    if revision != "missing-pr" && !heads.contains(&revision) {
        return false;
    }
    let run_id = value_or_empty(run.get("id"));
    let head_sha = metadata(child, "repair_artifact_head_sha", Value::Null);
    let artifact_url = metadata(child, "repair_artifact_url", Value::Null);
    let bound = is_lower_uuid(&run_id)
        && metadata_equals(child, "repair_artifact_run_id", &run_id)
        && head_sha.as_str().is_some_and(|sha| heads.contains(sha))
        && (revision == "missing-pr" || head_sha.as_str().is_some_and(|sha| sha == revision))
        && py_truthy(&artifact_url)
        && canonical_value(&artifact_url)
            == canonical_value(&metadata(child, "source_pr_url", Value::Null));
    !bound
}

/// Whether the newest native run of this worker finished (and was not ignored).
#[must_use]
pub fn completed_worker(runs: &[Value], issue: &Value) -> bool {
    if runs.is_empty() || runs.iter().any(is_active_run) {
        return false;
    }
    let mut latest = &runs[0];
    let mut newest_key = run_key(latest);
    for run in &runs[1..] {
        let key = run_key(run);
        if key > newest_key {
            newest_key = key;
            latest = run;
        }
    }
    let ignored = metadata(issue, "todo_runner_ignore_terminal_run_id", Value::Null);
    if py_truthy(&ignored) && latest.get("id").is_some_and(|id| py_eq(id, &ignored)) {
        return false;
    }
    latest.get("status").and_then(Value::as_str) == Some("completed")
}

/// Admit a proposed non-delivery review, never infer no-action verification.
///
/// There is no PR revision to unlock. Current canonical base, real independent
/// verification and the separate no-action disposition remain downstream gates.
#[must_use]
pub fn idle_no_action_repair(child: &Value, runs: &[Value], source: &Value) -> bool {
    let head_sha = metadata(source, "handoff_no_action_head_sha", Value::Null);
    let evidence = metadata(
        source,
        "handoff_no_action_evidence",
        Value::String(String::new()),
    );
    let expected_key = format!(
        "managed-review-fix:{}:missing-pr",
        value_or_empty(source.get("id"))
    );
    let source_pr_url = metadata(child, "source_pr_url", Value::Null);
    if safety_reason(child).is_some_and(|reason| !reason.is_empty())
        || child.get("status").and_then(Value::as_str) != Some("in_review")
        || py_truthy(&metadata(source, "sdk_wave_id", Value::Null))
        || !matches!(
            metadata(source, "handoff_no_action_candidate", Value::Null),
            Value::Bool(true)
        )
        || !is_sha(&value_or_empty(Some(&head_sha)))
        || value_or_empty(Some(&evidence)).chars().count() < 120
        || metadata(child, "dedupe_key", Value::Null)
            .as_str()
            .is_none_or(|key| key != expected_key)
        || !(source_pr_url.is_null() || source_pr_url.as_str().is_some_and(str::is_empty))
        || !completed_worker(runs, child)
    {
        return false;
    }
    if !runs.iter().all(is_terminal_run) {
        return false;
    }
    let Some(stamps) = stamps_of(runs) else {
        return false;
    };
    let latest = newest(&stamps);
    latest.len() == 1 && is_lower_uuid(&value_or_empty(runs[latest[0]].get("id")))
}

/// The exact-HEAD publication hold, or why the stored hold is unusable.
#[must_use]
pub fn publication_hold_reason(issue: &Value, head: Option<&str>) -> Option<String> {
    let held = metadata(issue, "delivery_publication_hold_head", Value::Null);
    if held.is_null() {
        return None;
    }
    let Some(held) = held.as_str().filter(|held| is_sha(held)) else {
        return Some("publication_hold_invalid".to_owned());
    };
    if head == Some(held) {
        Some("protected_publication_requires_separation".to_owned())
    } else {
        None
    }
}

/// Explicit per-source review permission never grants publication permission.
#[must_use]
pub fn review_only(issue: &Value) -> bool {
    matches!(
        metadata(issue, "delivery_review_only", Value::Null),
        Value::Bool(true)
    )
}

/// The publication hold as an independent review of this source sees it.
#[must_use]
pub fn review_publication_reason(issue: &Value, head: Option<&str>) -> Option<String> {
    let reason = publication_hold_reason(issue, head);
    // Keep the exact-HEAD hold authoritative for delivery. The opt-in permits
    // independent inspection/verdict only; malformed holds still fail closed.
    if review_only(issue) && reason.as_deref() == Some("protected_publication_requires_separation")
    {
        return None;
    }
    reason
}

/// Why delivery must not merge this issue's PRs, or `None` when it may.
///
/// `closing_only` is the already-MERGED source bookkeeping path: a consumed
/// exact-head receipt can authorize only that path, and OPEN/mixed/unknown PRs
/// always keep the publication guards. The receipt guard itself arrives as
/// [`PublishedReceiptGuard`] because its checks live in another crate.
#[must_use]
pub fn delivery_guard_reason(
    issue: &Value,
    prs: &[Value],
    closing_only: bool,
    guard: Option<&PublishedReceiptGuard>,
) -> Option<String> {
    // A consumed exact-head receipt can authorize only already-MERGED source
    // bookkeeping. OPEN/mixed/unknown PRs always keep the publication guards.
    if closing_only
        && guard.is_some_and(|guard| guard.all_merged)
        && !metadata(issue, CONSUMED_RECEIPT_KEY, Value::Null).is_null()
    {
        return guard.and_then(|guard| guard.guard_reason.clone());
    }
    if review_only(issue) {
        return Some("review_only_publication_disabled".to_owned());
    }
    let authorized = metadata(issue, "merge_authorized", Value::Null);
    if !authorized.is_null() && !matches!(authorized, Value::Bool(true)) {
        return Some(
            if matches!(authorized, Value::Bool(false)) {
                "merge_not_authorized"
            } else {
                "merge_authorization_invalid"
            }
            .to_owned(),
        );
    }
    for pr in prs {
        let Some(head) = pr.get("head").filter(|head| py_truthy(head)) else {
            return Some("pr_head_missing".to_owned());
        };
        if let Some(reason) = publication_hold_reason(issue, Some(&value_or_empty_of(head))) {
            return Some(reason);
        }
    }
    None
}

/// `{40 lowercase hex}`.
fn is_sha(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `managed-review-fix:<id>:<40 hex>`, `:missing-pr`, or nothing usable.
fn is_repair_revision(revision: &str) -> bool {
    is_sha(revision) || revision == "missing-pr"
}

/// `{8}-{4}-{4}-{4}-{12}` lowercase hex, the native run id shape.
fn is_lower_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
}

/// Python's URL scheme grammar, as much of it as a scheme needs here.
fn is_url_scheme(text: &str) -> bool {
    let mut characters = text.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn is_active_run(run: &Value) -> bool {
    run.get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| ACTIVE_RUN_STATUSES.contains(&status))
}

fn is_terminal_run(run: &Value) -> bool {
    run.get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| TERMINAL_RUN_STATUSES.contains(&status))
}

/// `str(x.get("started_at") or x.get("created_at") or "")`, the newest-run key.
fn run_key(run: &Value) -> String {
    first_truthy(run.get("started_at"), run.get("created_at")).map_or_else(String::new, py_str)
}

/// Python reads each run's stamp; a spell this port cannot read fails the caller.
fn stamps_of(runs: &[Value]) -> Option<Vec<i128>> {
    let mut stamps = Vec::with_capacity(runs.len());
    for run in runs {
        let text = run_key(run).replace('Z', "+00:00");
        let stamp = parse_stamp(&text).filter(|stamp| stamp.offset_present())?;
        stamps.push(stamp.micros());
    }
    Some(stamps)
}

/// The positions of the newest stamps, which is more than one on a real tie.
fn newest(stamps: &[i128]) -> Vec<usize> {
    let Some(newest) = stamps.iter().max() else {
        return Vec::new();
    };
    stamps
        .iter()
        .enumerate()
        .filter(|(_, stamp)| *stamp == newest)
        .map(|(index, _)| index)
        .collect()
}

/// `metadata(issue, key) == text`, where a non-string value is never equal.
fn metadata_equals(issue: &Value, key: &str, text: &str) -> bool {
    metadata(issue, key, Value::Null)
        .as_str()
        .is_some_and(|value| value == text)
}

/// `canonical_github_url` over a value, which leaves a non-string unchanged.
fn canonical_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(canonical_github_url(text)),
        other => other.clone(),
    }
}

/// Python's `str(value)` for a stamp or identifier field.
fn value_or_empty(value: Option<&Value>) -> String {
    first_truthy(value, None).map_or_else(String::new, py_str)
}

/// [`value_or_empty`] for an owned value.
fn value_or_empty_of(value: &Value) -> String {
    value_or_empty(Some(value))
}

/// The first truthy of two optional values, as Python's `a or b` reads them.
fn first_truthy<'a>(first: Option<&'a Value>, second: Option<&'a Value>) -> Option<&'a Value> {
    first
        .filter(|value| py_truthy(value))
        .or_else(|| second.filter(|value| py_truthy(value)))
}

/// `str(first or second or "")`, which is `""` when neither is truthy.
fn first_truthy_text(first: Option<&Value>, second: Option<&Value>) -> String {
    first_truthy(first, second).map_or_else(String::new, py_str)
}

/// Python truthiness for the JSON shapes these predicates read.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Python `str(value)`. Containers use Python's `repr`, which no reason string
/// or SHA-40 comparison in this crate can ever match.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python `repr(value)` for the JSON shapes these predicates read.
fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_repr_string(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr_string(key), py_repr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python's quote choice for a `repr` string.
fn py_repr_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `==` for the scalars and containers these predicates compare.
fn py_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => match (left.as_i64(), right.as_i64()) {
            (Some(left), Some(right)) => left == right,
            _ => left.as_f64() == right.as_f64(),
        },
        // Python compares bool with int numerically.
        (Value::Bool(flag), Value::Number(number)) | (Value::Number(number), Value::Bool(flag)) => {
            number.as_f64() == Some(if *flag { 1.0 } else { 0.0 })
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| py_eq(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|other| py_eq(value, other)))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_shape_is_reachable() {
        let requests = [
            json!({"op": "checks_reason", "rollup": []}),
            json!({"op": "pr_reason", "view": {"state": "CLOSED"}}),
            json!({"op": "repairable_reason", "reason": "checks_failed"}),
            json!({"op": "repo_and_number", "url": "https://github.com/eiei114/x/pull/1", "owners": ["eiei114"]}),
            json!({"op": "repair_child_revision", "child": {"metadata": {}}}),
            json!({"op": "repair_child_superseded_never_ran", "child": {}, "runs": [], "current_heads": []}),
            json!({"op": "repair_child_superseded_terminal", "child": {}, "runs": [], "current_heads": []}),
            json!({"op": "repair_child_locks_revision", "child": {}, "runs": [], "current_heads": []}),
            json!({"op": "completed_worker", "runs": [], "issue": null}),
            json!({"op": "idle_no_action_repair", "child": {}, "runs": [], "source": {}}),
            json!({"op": "publication_hold_reason", "issue": {}, "head": null}),
            json!({"op": "review_only", "issue": {}}),
            json!({"op": "review_publication_reason", "issue": {}, "head": null}),
            json!({"op": "delivery_guard_reason", "issue": {}, "prs": [], "closing_only": false}),
        ];
        for request in requests {
            assert!(handle(request.clone()).is_ok(), "{request}");
        }
    }

    #[test]
    fn unknown_operation_is_an_invalid_request() {
        let error = handle(json!({"op": "snapshot", "issue": {}})).unwrap_err();
        assert_eq!(
            error.message,
            "invalid managed review delivery request shape"
        );
    }

    #[test]
    fn foreign_pr_url_is_a_failed_reason() {
        let error = repo_and_number(
            "https://github.com/other/repo/pull/7",
            &["eiei114".to_owned()],
        )
        .unwrap_err();
        assert_eq!(error.message, "pr_outside_owned_repo_allowlist");
        assert_eq!(
            repo_and_number(
                "https://github.com/eiei114/repo/pull/07",
                &["eiei114".to_owned()]
            ),
            Ok(("eiei114/repo".to_owned(), 7))
        );
    }

    #[test]
    fn hold_and_review_permission_keep_the_exact_head() {
        let head = "a".repeat(40);
        let issue = json!({"metadata": {"delivery_review_only": true, "delivery_publication_hold_head": head}});
        assert_eq!(
            publication_hold_reason(&issue, Some(&head)).as_deref(),
            Some("protected_publication_requires_separation")
        );
        assert_eq!(review_publication_reason(&issue, Some(&head)), None);
        let malformed = json!({"metadata": {"delivery_review_only": true, "delivery_publication_hold_head": true}});
        assert_eq!(
            review_publication_reason(&malformed, Some(&head)).as_deref(),
            Some("publication_hold_invalid")
        );
    }

    #[test]
    fn closing_only_needs_the_supplied_receipt_guard() {
        let issue = json!({"metadata": {CONSUMED_RECEIPT_KEY: "digest"}});
        let prs = vec![json!({"state": "MERGED", "link_state": "merged", "head": "a".repeat(40)})];
        let guard = PublishedReceiptGuard {
            all_merged: true,
            guard_reason: Some("consumed_publication_quality_unverified".to_owned()),
        };
        assert_eq!(
            delivery_guard_reason(&issue, &prs, true, Some(&guard)).as_deref(),
            Some("consumed_publication_quality_unverified")
        );
        assert_eq!(delivery_guard_reason(&issue, &prs, true, None), None);
    }

    #[test]
    fn halving_stops_at_the_floor_and_never_touches_the_verdict() {
        let mut updates = Map::new();
        updates.insert(EVIDENCE_KEY.to_owned(), json!("x".repeat(1000)));
        updates.insert("delivery_review_heads".to_owned(), json!({"h": "approved"}));
        let mut lengths = Vec::new();
        loop {
            let (shrunk, next) =
                shrink_review_evidence(&updates, "metadata exceeds the 8KB size limit");
            if !shrunk {
                break;
            }
            assert_eq!(
                next["delivery_review_heads"],
                updates["delivery_review_heads"]
            );
            updates = next;
            lengths.push(updates[EVIDENCE_KEY].as_str().unwrap().len());
        }
        assert_eq!(lengths, vec![500, 250, 125]);
    }

    #[test]
    fn planners_are_reachable_through_handle() {
        let plan = handle(
            json!({"op": "metadata_eviction_plan", "issue_metadata": {}, "updates": {"a": 1}}),
        );
        assert_eq!(plan.unwrap(), json!({"evict": [], "keep": []}));
        let fitted = handle(json!({"op": "fit_evidence_to_byte_budget", "updates": {"a": 1}}));
        assert_eq!(fitted.unwrap(), json!({"a": 1}));
        let shrunk = handle(json!({"op": "shrink_review_evidence", "updates": {}, "exc": ""}));
        assert_eq!(shrunk.unwrap()["shrunk"], json!(false));
    }
}
