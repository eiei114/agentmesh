//! Offline cooldown decisions for the review handoff harvester.

use std::borrow::Cow;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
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

pub fn handle(request: Value) -> Result<Value, OpsError> {
    let issue = request
        .get("issue")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
    match request.get("operation").and_then(Value::as_str) {
        Some("handoff_cooldown_hours") => Ok(json!(handoff_cooldown_hours(issue))),
        Some("should_skip_handoff_check") => {
            let now = request
                .get("now")
                .and_then(Value::as_str)
                .and_then(parse_timestamp)
                .ok_or_else(|| OpsError::invalid_request("now must be an RFC 3339 timestamp"))?;
            let head = match request.get("current_pr_head_sha") {
                None | Some(Value::Null) => None,
                Some(Value::String(sha)) => Some(sha.as_str()),
                _ => {
                    return Err(OpsError::invalid_request(
                        "current_pr_head_sha must be a string or null",
                    ))
                }
            };
            Ok(should_skip_handoff_check(issue, now, head).unwrap_or(Value::Null))
        }
        _ => Err(OpsError::invalid_request("unsupported operation")),
    }
}
