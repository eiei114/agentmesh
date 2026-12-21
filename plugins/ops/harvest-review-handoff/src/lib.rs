//! Offline cooldown and handoff classification decisions for the review
//! handoff harvester.

use std::borrow::Cow;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{macros::offset, Duration, OffsetDateTime};

pub const CLEAN_HANDOFF_COOLDOWN_HOURS: i64 = 24;
pub const REPAIR_WRITEBACK_COOLDOWN_HOURS: i64 = 6;

type Issue = Map<String, Value>;

// Multica can JSON-encode the metadata map or its values. Decode each once;
// a quoted "true" decodes to a string, not the boolean True.
fn decode(value: &Value) -> Cow<'_, Value> {
    if let Some(raw) = value.as_str() {
        let text = raw.trim();
        if text.is_empty() {
            return Cow::Owned(Value::String(String::new()));
        }
        if matches!(text, "true" | "false")
            || (text.starts_with('"') && text.ends_with('"'))
            || text.starts_with(['[', '{'])
        {
            return serde_json::from_str(text).map_or(Cow::Borrowed(value), Cow::Owned);
        }
    }
    Cow::Borrowed(value)
}

fn metadata(issue: &Issue) -> Cow<'_, Value> {
    let inner = issue
        .get("issue")
        .and_then(Value::as_object)
        .unwrap_or(issue);
    decode(inner.get("metadata").unwrap_or(&Value::Null))
}

fn field<'a>(meta: &'a Value, key: &str) -> Cow<'a, Value> {
    decode(meta.get(key).unwrap_or(&Value::Null))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn text(value: &Value) -> Cow<'_, str> {
    match value {
        value if !truthy(value) => Cow::Borrowed(""),
        Value::String(s) => Cow::Borrowed(s),
        Value::Bool(true) => Cow::Borrowed("True"),
        value => Cow::Owned(value.to_string()),
    }
}

fn first_truthy<'a>(first: &'a Value, fallback: &'a Value) -> &'a Value {
    if truthy(first) {
        first
    } else {
        fallback
    }
}

fn parse_timestamp(raw: &str) -> Option<OffsetDateTime> {
    // RFC3339 is the controller's wire format. Compare at Python datetime's
    // microsecond precision, not the parser's nanosecond precision.
    let stamp = OffsetDateTime::parse(raw, &Rfc3339).ok()?;
    if stamp.year() == 0 || raw.as_bytes().get(17..19) == Some(b"60") {
        return None;
    }
    let jst = stamp.checked_to_offset(offset!(+9))?;
    if jst.year() == 0 {
        return None;
    }
    jst.replace_microsecond(jst.microsecond()).ok()
}

fn isoformat(stamp: OffsetDateTime) -> String {
    let mut rendered = format!(
        "{}T{:02}:{:02}:{:02}",
        stamp.date(),
        stamp.hour(),
        stamp.minute(),
        stamp.second()
    );
    if stamp.microsecond() != 0 {
        rendered.push_str(&format!(".{:06}", stamp.microsecond()));
    }
    rendered.push_str("+09:00");
    rendered
}

fn cooldown_for(meta: &Value) -> Option<i64> {
    let handoff = field(meta, "review_handoff_quality");
    let scenario = field(meta, "verification_scenario_quality");
    if !matches!(handoff.as_str(), Some("good" | "complete" | "present"))
        || !matches!(
            scenario.as_str(),
            Some("good" | "complete" | "present" | "manual_not_needed_declared")
        )
    {
        return None;
    }

    let reason = field(meta, "review_handoff_repair_reason");
    let needed = field(meta, "review_handoff_repair_needed");
    if !matches!(text(&reason).as_ref(), "" | "none") && !truthy(&needed) {
        Some(REPAIR_WRITEBACK_COOLDOWN_HOURS)
    } else {
        Some(CLEAN_HANDOFF_COOLDOWN_HOURS)
    }
}

pub fn handoff_cooldown_hours(issue: &Issue) -> Option<i64> {
    cooldown_for(&metadata(issue))
}

pub fn should_skip_handoff_check(
    issue: &Issue,
    now: OffsetDateTime,
    current_pr_head_sha: Option<&str>,
) -> Option<Value> {
    let meta = metadata(issue);
    let checked_at = parse_timestamp(&text(&field(&meta, "review_handoff_checked_at")))?;
    let stored_head = field(&meta, "review_handoff_pr_head_sha");
    let metadata_head = field(&meta, "pr_head_sha");
    let stored = text(first_truthy(&stored_head, &metadata_head));
    let fallback = text(&metadata_head);
    let stored = stored.trim();
    let current = current_pr_head_sha.unwrap_or(&fallback).trim();
    if !stored.is_empty() && !current.is_empty() && stored != current {
        return None;
    }

    let issue_key = text(first_truthy(
        issue.get("identifier").unwrap_or(&Value::Null),
        issue.get("id").unwrap_or(&Value::Null),
    ));
    let head = [current, stored].into_iter().find(|sha| !sha.is_empty());
    let repair_head = field(&meta, "review_handoff_last_repair_pr_head_sha");
    let repair_sha = text(&repair_head);
    let repair_sha = repair_sha.trim();
    let until = parse_timestamp(&text(&field(&meta, "review_handoff_no_action_until")));
    if let Some(until) = until.filter(|until| {
        *until > now && (repair_sha.is_empty() || current.is_empty() || repair_sha == current)
    }) {
        return Some(json!({
            "issue_key": issue_key,
            "reason": "repair_fingerprint_cooldown_active",
            "cooldown_until": isoformat(until),
            "pr_head_sha": head,
        }));
    }

    let (hours, reason) = if field(&meta, "review_handoff_repair_needed").as_bool() == Some(true) {
        (
            REPAIR_WRITEBACK_COOLDOWN_HOURS,
            "repair_handoff_cooldown_active",
        )
    } else {
        (cooldown_for(&meta)?, "clean_handoff_cooldown_active")
    };
    if now - checked_at >= Duration::hours(hours) {
        return None;
    }
    Some(json!({
        "issue_key": issue_key,
        "reason": reason,
        "cooldown_hours": hours,
        "checked_at": isoformat(checked_at),
        "pr_head_sha": head,
    }))
}

fn status_of(issue: &Issue) -> String {
    text(issue.get("status").unwrap_or(&Value::Null)).into_owned()
}

fn meta_text(meta: &Value, key: &str) -> String {
    text(&field(meta, key)).into_owned()
}

/// `harvest-review-handoff.py:has_pr_binding`.
pub fn has_pr_binding(issue: &Issue) -> bool {
    let meta = metadata(issue);
    !meta_text(&meta, "pr_url").trim().is_empty()
        || truthy(&field(&meta, "pr_number"))
        || !meta_text(&meta, "pr_head_sha").trim().is_empty()
}

/// `harvest-review-handoff.py:is_pr_bound_candidate`; `now` is a request field.
pub fn is_pr_bound_candidate(
    issue: &Issue,
    now: OffsetDateTime,
    completed_within_hours: i64,
) -> bool {
    let meta = metadata(issue);
    let status = status_of(issue);
    if status == "in_review" && has_pr_binding(issue) {
        return true;
    }
    if matches!(status.as_str(), "done" | "completed") {
        if !truthy(&field(&meta, "pr_required")) {
            return false;
        }
        let stamp = first_truthy(
            issue.get("updated_at").unwrap_or(&Value::Null),
            issue.get("created_at").unwrap_or(&Value::Null),
        );
        let updated = stamp.as_str().and_then(parse_timestamp);
        if updated.is_some_and(|updated| now - updated > Duration::hours(completed_within_hours)) {
            return false;
        }
        return has_pr_binding(issue) || truthy(&field(&meta, "source_pr_url"));
    }
    if meta_text(&meta, "task_kind") == "review_fix" {
        return truthy(&field(&meta, "source_issue_id")) || truthy(&field(&meta, "source_pr_url"));
    }
    false
}

/// `harvest-review-handoff.py:metadata_handoff_is_current`. A missing or empty
/// `current_sha` falls back to the issue's own `pr_head_sha`.
pub fn metadata_handoff_is_current(issue: &Issue, current_sha: Option<&str>) -> bool {
    let meta = metadata(issue);
    let handoff = meta_text(&meta, "review_handoff_quality");
    let scenario = meta_text(&meta, "verification_scenario_quality");
    if !matches!(handoff.as_str(), "good" | "complete" | "present")
        || !matches!(
            scenario.as_str(),
            "good" | "complete" | "present" | "manual_not_needed_declared"
        )
        || field(&meta, "review_handoff_repair_needed").as_bool() != Some(false)
    {
        return false;
    }
    let own = meta_text(&meta, "pr_head_sha");
    let current = match current_sha {
        Some(sha) if !sha.is_empty() => sha,
        _ => own.as_str(),
    };
    let stored = meta_text(&meta, "review_handoff_pr_head_sha");
    let (current, stored) = (current.trim(), stored.trim());
    !current.is_empty() && !stored.is_empty() && current == stored
}

/// `harvest-review-handoff.py:repair_fingerprint`: SHA-256 of the exact
/// `<issue_id>|<pr_head_sha>|<repair_reason>` string (not JSON).
pub fn repair_fingerprint(issue_id: &str, pr_head_sha: &str, repair_reason: &str) -> String {
    let raw = format!("{issue_id}|{pr_head_sha}|{repair_reason}");
    hex::encode(Sha256::digest(raw.as_bytes()))
}

const REQUIRED_SCENARIO_HEADINGS: [&str; 5] = [
    "確認シナリオ",
    "操作手順",
    "期待結果",
    "確認コマンド",
    "注意する失敗パターン",
];

fn assess_verification_scenario(body: &str) -> &'static str {
    if ["手動確認不要", "manual_not_needed"]
        .iter()
        .any(|marker| body.contains(marker))
    {
        return "manual_not_needed_declared";
    }
    if !REQUIRED_SCENARIO_HEADINGS[..2]
        .iter()
        .any(|heading| body.contains(heading))
    {
        return "missing";
    }
    if REQUIRED_SCENARIO_HEADINGS
        .iter()
        .any(|heading| !body.contains(heading))
    {
        return "insufficient";
    }
    "good"
}

fn issue_body_text(issue: &Issue) -> String {
    let body = text(issue.get("description").unwrap_or(&Value::Null)).into_owned();
    if body.starts_with("---\n") {
        if let Some((_, rest)) = body.split_once("\n---\n") {
            return rest.to_owned();
        }
    }
    body
}

/// `harvest-review-handoff.py:assess_handoff` with the evidence already
/// resolved by the caller.
pub fn assess_handoff(
    issue: &Issue,
    evidence_text: Option<&str>,
    current_pr_head_sha: Option<&str>,
    evidence_surfaces: Option<Vec<String>>,
) -> Value {
    let meta = metadata(issue);
    let issue_key = text(first_truthy(
        issue.get("identifier").unwrap_or(&Value::Null),
        issue.get("id").unwrap_or(&Value::Null),
    ))
    .into_owned();
    let status = status_of(issue);
    let pr_url = {
        let own = meta_text(&meta, "pr_url");
        let source = meta_text(&meta, "source_pr_url");
        if own.is_empty() { source } else { own }.trim().to_owned()
    };
    let pr_number = field(&meta, "pr_number").into_owned();
    let pr_head_sha = {
        let own = meta_text(&meta, "pr_head_sha");
        match current_pr_head_sha {
            Some(sha) if !sha.is_empty() => sha.trim().to_owned(),
            _ => own.trim().to_owned(),
        }
    };
    let body = evidence_text
        .map(str::to_owned)
        .unwrap_or_else(|| issue_body_text(issue));
    let scenario_quality = if metadata_handoff_is_current(issue, Some(&pr_head_sha)) {
        "good"
    } else {
        assess_verification_scenario(&body)
    };

    let (feedback_code, repair_needed, repair_reason, handoff_quality, result_type) =
        if pr_url.is_empty() && !truthy(&pr_number) && pr_head_sha.is_empty() {
            (
                "pr_binding_missing",
                true,
                "missing_pr_binding",
                "missing",
                "repair_needed",
            )
        } else if scenario_quality == "missing" {
            (
                "scenario_missing",
                true,
                "missing_verification_scenario",
                "missing",
                "repair_needed",
            )
        } else if scenario_quality == "insufficient" {
            (
                "scenario_insufficient",
                true,
                "unclear_test_commands",
                "insufficient",
                "repair_needed",
            )
        } else {
            ("clean_handoff", false, "none", "good", "clean_handoff")
        };

    let burden = if repair_needed && pr_url.is_empty() {
        "high"
    } else if repair_needed && matches!(scenario_quality, "missing" | "insufficient") {
        "medium"
    } else {
        "low"
    };
    let or_null = |value: &str| {
        if value.is_empty() {
            Value::Null
        } else {
            json!(value)
        }
    };

    let mut writeback = Map::new();
    for (key, value) in [
        ("feedback_last_feedback_code", json!(feedback_code)),
        (
            "feedback_same_scope_key",
            if pr_url.is_empty() {
                Value::Null
            } else {
                json!(format!("review-feedback-harvester:{pr_url}"))
            },
        ),
        ("review_handoff_checked_at", Value::Null),
        ("review_handoff_quality", json!(handoff_quality)),
        ("verification_scenario_quality", json!(scenario_quality)),
        ("review_burden_estimate", json!(burden)),
        ("review_handoff_repair_needed", json!(repair_needed)),
        ("review_handoff_repair_reason", json!(repair_reason)),
        ("review_handoff_pr_head_sha", or_null(&pr_head_sha)),
    ] {
        writeback.insert(key.to_owned(), value);
    }
    if repair_needed {
        writeback.insert(
            "review_handoff_last_repair_pr_head_sha".to_owned(),
            or_null(&pr_head_sha),
        );
        writeback.insert("review_handoff_no_action_until".to_owned(), Value::Null);
        writeback.insert(
            "review_handoff_repair_fingerprint".to_owned(),
            json!(repair_fingerprint(&issue_key, &pr_head_sha, repair_reason)),
        );
    }

    let surfaces = match evidence_surfaces {
        Some(list) if !list.is_empty() => list,
        _ => vec!["issue_description".to_owned()],
    };
    json!({
        "issue_id": text(issue.get("id").unwrap_or(&Value::Null)),
        "issue_key": issue_key,
        "issue_identifier": issue_key,
        "issue_status": status,
        "pr_url": or_null(&pr_url),
        "pr_number": pr_number,
        "pr_head_sha": or_null(&pr_head_sha),
        "verification_scenario_quality": scenario_quality,
        "review_handoff_quality": handoff_quality,
        "review_burden_estimate": burden,
        "repair_needed": repair_needed,
        "repair_reason": repair_reason,
        "feedback_code": feedback_code,
        "result_type": result_type,
        "rerun_allowed": !matches!(status.as_str(), "done" | "completed" | "cancelled" | "closed"),
        "routed_agent": field(&meta, "routed_agent").into_owned(),
        "evidence_surfaces": surfaces,
        "metadata_writeback": writeback,
    })
}

const UNAVAILABLE_MESSAGE: &str = "PR URL is required to verify live HEAD and PR body";

/// Classify a handoff from stored metadata plus bounded live PR evidence, as
/// `discover` does after `fetch_pr_handoff_evidence`. An uninspected PR (or one
/// without a head) is a distinct `skipped` outcome, never a pass or a failure.
fn assess_with_evidence(issue: &Issue, evidence: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue_key = text(first_truthy(
        issue.get("identifier").unwrap_or(&Value::Null),
        issue.get("id").unwrap_or(&Value::Null),
    ))
    .into_owned();
    let skipped = |code: String, message: &str| {
        json!({
            "outcome": "skipped",
            "warning": {"code": code, "issue_key": issue_key, "message": message},
            "skipped": {"issue_key": issue_key, "reason": if code == "pr_head_sha_unavailable" {
                "pr_head_sha_unavailable"
            } else {
                "pr_handoff_evidence_unavailable"
            }},
        })
    };
    let inspected = match evidence.get("inspected") {
        Some(Value::Bool(flag)) => *flag,
        _ => {
            return Err(OpsError::invalid_request(
                "evidence.inspected must be a boolean",
            ))
        }
    };
    let optional_str = |key: &str| match evidence.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        _ => Err(OpsError::invalid_request(format!(
            "evidence.{key} must be a string or null"
        ))),
    };
    if !inspected {
        let reason = optional_str("unavailable_reason")?
            .filter(|reason| !reason.is_empty())
            .unwrap_or("pr_handoff_evidence_unavailable");
        return Ok(skipped(reason.to_owned(), UNAVAILABLE_MESSAGE));
    }
    let head = optional_str("head_ref_oid")?.unwrap_or("").trim();
    if head.is_empty() {
        return Ok(skipped(
            "pr_head_sha_unavailable".to_owned(),
            "gh pr view returned no headRefOid",
        ));
    }
    let pr_body = optional_str("body")?.unwrap_or("");
    let combined = format!("{}\n{pr_body}", issue_body_text(issue));
    Ok(json!({
        "outcome": "assessed",
        "assessment": assess_handoff(
            issue,
            Some(&combined),
            Some(head),
            Some(vec!["issue_description".to_owned(), "pr_body".to_owned()]),
        ),
    }))
}

/// `harvest-review-handoff.py:compact_primary_handoff`.
pub fn compact_primary_handoff(
    repair_candidates: &[Value],
    clean_handoffs: &[Value],
) -> Result<Value, OpsError> {
    let candidates = if repair_candidates.is_empty() {
        clean_handoffs
    } else {
        repair_candidates
    };
    let Some(first) = candidates.first() else {
        return Ok(json!({}));
    };
    let item = first
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("handoff items must be objects"))?;
    let mut compact = Map::new();
    for key in [
        "issue_id",
        "issue_key",
        "issue_identifier",
        "issue_status",
        "pr_url",
        "pr_number",
        "pr_head_sha",
        "verification_scenario_quality",
        "review_handoff_quality",
        "review_burden_estimate",
        "repair_needed",
        "repair_reason",
        "feedback_code",
        "result_type",
        "rerun_allowed",
        "routed_agent",
    ] {
        let Some(value) = item.get(key) else { continue };
        let empty = match value {
            Value::Null => true,
            Value::String(s) => s.is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Object(o) => o.is_empty(),
            _ => false,
        };
        if !empty {
            compact.insert(key.to_owned(), value.clone());
        }
    }
    Ok(Value::Object(compact))
}

fn request_now(request: &Value) -> Result<OffsetDateTime, OpsError> {
    request
        .get("now")
        .and_then(Value::as_str)
        .and_then(parse_timestamp)
        .ok_or_else(|| OpsError::invalid_request("now must be an RFC 3339 timestamp"))
}

fn request_str<'a>(request: &'a Value, key: &str) -> Result<&'a str, OpsError> {
    request
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

fn request_list<'a>(request: &'a Value, key: &str) -> Result<&'a [Value], OpsError> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        _ => Err(OpsError::invalid_request(format!("{key} must be an array"))),
    }
}

pub fn handle(request: Value) -> Result<Value, OpsError> {
    let operation = request.get("operation").and_then(Value::as_str);
    match operation {
        Some("repair_fingerprint") => {
            return Ok(json!(repair_fingerprint(
                request_str(&request, "issue_id")?,
                request_str(&request, "pr_head_sha")?,
                request_str(&request, "repair_reason")?,
            )))
        }
        Some("compact_primary_handoff") => {
            return compact_primary_handoff(
                request_list(&request, "repair_candidates")?,
                request_list(&request, "clean_handoffs")?,
            )
        }
        _ => {}
    }
    let issue = request
        .get("issue")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
    let optional_sha = |key: &str| match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(sha)) => Ok(Some(sha.as_str())),
        _ => Err(OpsError::invalid_request(format!(
            "{key} must be a string or null"
        ))),
    };
    match operation {
        Some("handoff_cooldown_hours") => Ok(json!(handoff_cooldown_hours(issue))),
        Some("should_skip_handoff_check") => {
            let now = request_now(&request)?;
            let head = optional_sha("current_pr_head_sha")?;
            Ok(should_skip_handoff_check(issue, now, head).unwrap_or(Value::Null))
        }
        Some("has_pr_binding") => Ok(json!(has_pr_binding(issue))),
        Some("is_pr_bound_candidate") => {
            let now = request_now(&request)?;
            let hours = request
                .get("completed_within_hours")
                .and_then(Value::as_i64)
                .filter(|hours| hours.abs() <= 100_000_000)
                .ok_or_else(|| {
                    OpsError::invalid_request("completed_within_hours must be a bounded integer")
                })?;
            Ok(json!(is_pr_bound_candidate(issue, now, hours)))
        }
        Some("metadata_handoff_is_current") => Ok(json!(metadata_handoff_is_current(
            issue,
            optional_sha("current_sha")?
        ))),
        Some("assess_handoff") => {
            let evidence = request
                .get("evidence")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("evidence must be an object"))?;
            assess_with_evidence(issue, evidence)
        }
        _ => Err(OpsError::invalid_request("unsupported operation")),
    }
}
