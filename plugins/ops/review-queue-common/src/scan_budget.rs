//! Scan-budget, decay, rotation and input-fingerprint decisions.
//!
//! Advisory bookkeeping only: nothing here probes, approves, merges or mutates.
//! The caller passes the ledger document and the clock reading (`now`, an ISO
//! timestamp); this module never reads the wall clock. Python's `inf` for a
//! never-scanned source cannot travel in JSON, so it is spelled `null`.

use std::cmp::Ordering;

use agentmesh_autopilot_heartbeat::parse_dt;
use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use agentmesh_ops_review_completion_native::digest_json;
use serde_json::{json, Map, Number, Value};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime, UtcOffset};

/// A source's recent consumption is bounded by one full pass budget.
pub const SCAN_ENTRY_USAGE_CAP: f64 = 768.0;
/// Per-pass request ceiling (`SCAN_REQUEST_BUDGET`).
pub const SCAN_REQUEST_BUDGET: u64 = 768;
const SCAN_BUDGET_DECAY_HOURS: f64 = 6.0;
const REVIEW_RETRY_HOURS: i64 = 6;

fn invalid(message: &str) -> OpsError {
    OpsError::invalid_request(message.to_owned())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
    }
}

fn object<'a>(value: Option<&'a Value>, what: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(&format!("{what} must be an object")))
}

fn clock(request: &Map<String, Value>) -> Result<OffsetDateTime, OpsError> {
    parse_dt(request.get("now").and_then(Value::as_str))
        .ok_or_else(|| invalid("now must be an ISO timestamp"))
}

/// Python `datetime.isoformat()` in the controller's fixed JST (+09:00).
fn isoformat_jst(at: OffsetDateTime) -> String {
    let jst = UtcOffset::from_hms(9, 0, 0).expect("valid offset");
    let at = at.to_offset(jst);
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    );
    let micros = at.microsecond();
    if micros != 0 {
        text.push_str(&format!(".{micros:06}"));
    }
    text.push_str("+09:00");
    text
}

fn seconds_between(later: OffsetDateTime, earlier: OffsetDateTime) -> f64 {
    let micros = (later - earlier).whole_microseconds();
    micros as f64 / 1e6
}

fn number(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Python `float(value)` for the JSON shapes a ledger can carry.
fn python_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(n) => n.as_f64(),
        Value::String(text) => {
            let text = text.trim();
            let bytes = text.as_bytes();
            let underscores_ok = !text.contains('_')
                || (!text.starts_with('_')
                    && !text.ends_with('_')
                    && !text.contains("__")
                    && bytes
                        .windows(3)
                        .all(|w| w[1] != b'_' || (w[0].is_ascii_digit() && w[2].is_ascii_digit())));
            if !underscores_ok {
                return None;
            }
            text.replace('_', "").parse::<f64>().ok()
        }
        _ => None,
    }
}

/// Python `int(entry.get("scans") or 0)`, falling back to 0 on `TypeError/ValueError`.
fn python_scans(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Bool(true)) => 1,
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.trunc() as i64)
            })
            .unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// `decayed_usage(entry, now)`.
pub fn decayed_usage(entry: &Value, now: OffsetDateTime) -> f64 {
    let Some(entry) = entry.as_object() else {
        return 0.0;
    };
    let Some(raw) = entry.get("usage").and_then(python_float) else {
        return 0.0;
    };
    // Python `min(max(0.0, x), cap)`: NaN loses both comparisons and yields 0.0.
    let floor = if raw > 0.0 { raw } else { 0.0 };
    let mut usage = if SCAN_ENTRY_USAGE_CAP < floor {
        SCAN_ENTRY_USAGE_CAP
    } else {
        floor
    };
    if let Some(at) = parse_dt(entry.get("at").and_then(Value::as_str)) {
        if now > at {
            let hours = seconds_between(now, at) / 3600.0 / SCAN_BUDGET_DECAY_HOURS;
            usage *= 0.5_f64.powf(hours);
        }
    }
    usage
}

/// `last_scan_age_hours(entry, now)`; `None` stands for Python's `inf`.
pub fn last_scan_age_hours(entry: &Value, now: OffsetDateTime) -> Option<f64> {
    let at = parse_dt(entry.as_object()?.get("at").and_then(Value::as_str))?;
    if now <= at {
        return None;
    }
    Some(seconds_between(now, at) / 3600.0)
}

fn staleness(entry: Option<&Value>, now: OffsetDateTime) -> f64 {
    entry
        .and_then(|entry| last_scan_age_hours(entry, now))
        .unwrap_or(f64::INFINITY)
}

fn container_len(value: Option<&Value>) -> Result<u64, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Array(items)) => Ok(items.len() as u64),
        Some(Value::Object(fields)) => Ok(fields.len() as u64),
        _ => Err(invalid("pr_heads must be a list")),
    }
}

fn scan_cost(row: &Map<String, Value>) -> Result<u64, OpsError> {
    let mut cost = 2 + 3 * container_len(row.get("pr_heads"))?;
    if row.get("role").and_then(Value::as_str) == Some("child") {
        cost += 2;
    }
    if row.get("reason").and_then(Value::as_str) == Some("unresolved_review_threads") {
        cost += 2;
    }
    Ok(cost)
}

fn op_estimate(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let rows = match request.get("rows") {
        Some(Value::Array(rows)) => rows,
        _ => return Err(invalid("rows must be a list")),
    };
    let costs = rows
        .iter()
        .map(|row| scan_cost(object(Some(row), "row")?))
        .collect::<Result<Vec<_>, _>>()?;
    let total: u64 = costs.iter().sum();
    let budget = match request.get("budget") {
        None | Some(Value::Null) => SCAN_REQUEST_BUDGET,
        Some(value) => value
            .as_u64()
            .filter(|budget| (1..=SCAN_REQUEST_BUDGET).contains(budget))
            .ok_or_else(|| invalid("review_scan_budget_invalid"))?,
    };
    Ok(json!({
        "costs": costs, "total": total, "budget": budget, "within_budget": total <= budget,
    }))
}

fn op_record(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let now = clock(request)?;
    let mut ledger = object(request.get("ledger"), "ledger")?.clone();
    let source = request
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("source must be a string"))?;
    let charged = match request.get("charged") {
        None => true,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("charged must be a boolean"))?,
    };
    // A deferred source did not receive the work, so it is never charged.
    if !charged {
        return Ok(Value::Object(ledger));
    }
    let cost = request
        .get("cost")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("cost must be a nonnegative integer"))?;
    let previous = ledger.get(source).cloned().unwrap_or(Value::Null);
    let scans = match previous.as_object() {
        Some(entry) => python_scans(entry.get("scans")),
        None => 0,
    };
    let usage = decayed_usage(&previous, now) + cost as f64;
    ledger.insert(
        source.to_owned(),
        json!({"usage": number(usage), "at": isoformat_jst(now), "scans": scans.saturating_add(1)}),
    );
    Ok(Value::Object(ledger))
}

fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        _ => Err(invalid("sort key must be a scalar")),
    }
}

/// Python `str(value or "")`.
fn or_empty_str(value: Option<&Value>) -> Result<String, OpsError> {
    match value {
        Some(value) if truthy(value) => py_str(value),
        _ => Ok(String::new()),
    }
}

fn op_fingerprint(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = object(request.get("issue"), "issue")?;
    let view = object(request.get("view"), "view")?;
    let list = |name: &str| match request.get(name) {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| object(Some(row), name))
            .collect::<Result<Vec<_>, _>>(),
        _ => Err(invalid(&format!("{name} must be a list"))),
    };
    let runs = list("runs")?;
    let repairs = list("repairs")?;

    let mut latest: Option<(&Map<String, Value>, String)> = None;
    for row in runs {
        let key = match row.get("started_at").filter(|v| truthy(v)) {
            Some(started) => py_str(started)?,
            None => or_empty_str(row.get("created_at"))?,
        };
        // Python `max` keeps the first of equal keys.
        if latest.as_ref().is_none_or(|(_, best)| key > *best) {
            latest = Some((row, key));
        }
    }
    let fact = |key: &str| {
        latest
            .as_ref()
            .and_then(|(row, _)| row.get(key).cloned())
            .unwrap_or(Value::Null)
    };
    let producer =
        json!({"id": fact("id"), "status": fact("status"), "completed_at": fact("completed_at")});

    let mut checks = view
        .get("statusCheckRollup")
        .cloned()
        .unwrap_or(Value::Null);
    if let Value::Array(items) = &mut checks {
        items.sort_by_cached_key(digest_json);
    }
    let mut keyed = repairs
        .into_iter()
        .map(|row| Ok((or_empty_str(row.get("id"))?, Value::Object(row.clone()))))
        .collect::<Result<Vec<_>, OpsError>>()?;
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let repairs: Vec<Value> = keyed.into_iter().map(|(_, row)| row).collect();

    let description = or_empty_str(issue.get("description"))?;
    let evidence: Map<String, Value> = [
        "sdk_wave_id",
        "sdk_versions",
        "sdk_smoke_head_sha",
        "completion_receipt_bundle_id",
        "checkout_preflight_verified_head",
        "checkout_preflight_evidence",
    ]
    .into_iter()
    .map(|key| (key.to_owned(), metadata(issue, key, Value::Null)))
    .collect();
    let fingerprint = digest_json(&json!({
        "scope": hex::encode(Sha256::digest(description.as_bytes())),
        "project": issue.get("project_id").cloned().unwrap_or(Value::Null),
        "head": view.get("headRefOid").cloned().unwrap_or(Value::Null),
        "base": view.get("baseRefOid").cloned().unwrap_or(Value::Null),
        "checks": checks, "producer": producer, "repairs": repairs, "evidence": evidence,
    }));
    Ok(json!({ "fingerprint": fingerprint }))
}

fn op_dedupe(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = object(request.get("issue"), "issue")?;
    let head = request
        .get("head")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("head must be a string"))?;
    let fingerprint = request
        .get("fingerprint")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("fingerprint must be a string"))?;
    let now = clock(request)?;

    let contexts = metadata(issue, "delivery_review_contexts", Value::Null);
    let contexts = match contexts {
        Value::Null => return Ok(json!({"suppress": false, "basis": "legacy_no_context"})),
        Value::Object(contexts) => contexts,
        _ => return Ok(json!({"suppress": false, "reason": "review_context_invalid"})),
    };
    let Some(row) = contexts.get(head) else {
        return Ok(json!({"suppress": false, "basis": "new_head"}));
    };
    let context_invalid = json!({"suppress": false, "reason": "review_context_invalid"});
    let Some(row) = row.as_object() else {
        return Ok(context_invalid);
    };
    let at = parse_dt(row.get("recorded_at").and_then(Value::as_str));
    let digest = row
        .get("input_sha256")
        .and_then(Value::as_str)
        .unwrap_or("");
    let verdict = row.get("verdict").and_then(Value::as_str);
    let well_formed = digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    let Some(at) = at.filter(|at| {
        well_formed && matches!(verdict, Some("approved" | "changes_requested")) && *at <= now
    }) else {
        return Ok(context_invalid);
    };
    let unchanged = verdict == Some("changes_requested") && digest == fingerprint;
    let retry = Duration::hours(REVIEW_RETRY_HOURS);
    Ok(json!({
        "suppress": unchanged && now - at < retry,
        "basis": if unchanged { "unchanged_rejected_inputs" } else { "changed_inputs" },
        "retry_after": if unchanged { Value::String(isoformat_jst(at + retry)) } else { Value::Null },
    }))
}

fn age_hours(value: Option<&Value>, now: OffsetDateTime) -> Value {
    let at = value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .and_then(|text| parse_dt(Some(text)));
    match at {
        Some(at) if at <= now => {
            // Python `round(x, 2)` is correctly rounded from the binary value.
            let hours = seconds_between(now, at) / 3600.0;
            number(format!("{hours:.2}").parse().unwrap_or(hours))
        }
        _ => Value::Null,
    }
}

fn op_queue_row(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = object(request.get("issue"), "issue")?;
    let snap = object(request.get("snap"), "snap")?;
    let now = clock(request)?;
    let prs = match snap.get("prs") {
        None => Vec::new(),
        Some(Value::Array(prs)) => prs
            .iter()
            .map(|pr| object(Some(pr), "pr"))
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid("prs must be a list")),
    };
    let field = |map: &Map<String, Value>, key: &str| map.get(key).cloned().unwrap_or(Value::Null);
    let pr_heads = prs
        .iter()
        .map(|pr| match (pr.get("url"), pr.get("head")) {
            (Some(url), Some(head)) => Ok(json!({"url": url, "head": head})),
            _ => Err(invalid("pr needs url and head")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let id = issue.get("id").ok_or_else(|| invalid("issue needs id"))?;
    let child = snap.get("artifact_contract").and_then(Value::as_str) == Some("parent_pr");
    let sdk_wave = truthy(&metadata(issue, "sdk_wave_id", Value::Null));
    let sdk_baseline_issue = truthy(&metadata(issue, "sdk_baseline_issue_id", Value::Null));
    Ok(json!({
        "issue": id, "key": field(issue, "identifier"), "project": field(issue, "project_id"),
        "status": field(issue, "status"), "role": if child { "child" } else { "source" },
        "parent": metadata(issue, "source_issue_id", Value::Null),
        "reason": field(snap, "reason"), "deferral_budget": field(snap, "deferral_budget"),
        "independent_reviewed": !prs.is_empty()
            && prs.iter().all(|pr| pr.get("independent_reviewed").is_some_and(truthy)),
        "sdk_baseline": sdk_wave && !sdk_baseline_issue,
        "issue_age_hours": age_hours(issue.get("created_at"), now),
        "inactivity_hours": age_hours(issue.get("last_activity_at"), now),
        "review_entered_at": null, "review_wait_coverage": "unknown_native_transition_time",
        "pr_heads": pr_heads,
    }))
}

/// Python `x // 24` for a float, as the age bucket in `rank`.
fn floor_div_24(age: f64) -> f64 {
    let modulus = age % 24.0;
    let mut quotient = (age - modulus) / 24.0;
    if modulus != 0.0 && modulus < 0.0 {
        quotient -= 1.0;
    }
    quotient.floor()
}

struct Rank {
    class: u8,
    sdk: u8,
    age_bucket: f64,
    staleness: f64,
    usage: f64,
}

fn cmp_f64(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn row_age(row: &Map<String, Value>) -> Result<f64, OpsError> {
    match row.get("issue_age_hours") {
        None | Some(Value::Null) => Ok(0.0),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(0.0)),
        _ => Err(invalid("issue_age_hours must be a number or null")),
    }
}

fn rank(
    row: &Map<String, Value>,
    ledger: &Map<String, Value>,
    now: OffsetDateTime,
) -> Result<Rank, OpsError> {
    let text = |key: &str| match row.get(key) {
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        None | Some(Value::Null) => Ok(None),
        _ => Err(invalid(&format!("row {key} must be a string or null"))),
    };
    let role = text("role")?.ok_or_else(|| invalid("row needs a role"))?;
    if role == "child" {
        return Ok(Rank {
            class: 3,
            sdk: 0,
            age_bucket: 0.0,
            staleness: f64::NEG_INFINITY,
            usage: 0.0,
        });
    }
    let source = text("issue")?.ok_or_else(|| invalid("row needs an issue"))?;
    let entry = ledger.get(source);
    let stale = staleness(entry, now);
    let usage = entry.map_or(0.0, |entry| decayed_usage(entry, now));
    let age = -floor_div_24(row_age(row)?);
    let reason = row.get("reason").filter(|v| !v.is_null());
    let reviewed = row.get("independent_reviewed").is_some_and(truthy);
    if reason.is_none_or(|v| !truthy(v)) && reviewed {
        return Ok(Rank {
            class: 0,
            sdk: 0,
            age_bucket: age,
            staleness: -stale,
            usage,
        });
    }
    let reviewable = match reason {
        None => true,
        Some(Value::String(reason)) => matches!(
            reason.as_str(),
            "independent_changes_requested"
                | "unresolved_review_threads"
                | "no_action_requires_review"
        ),
        Some(_) => false,
    };
    let sdk = u8::from(!row.get("sdk_baseline").is_some_and(truthy));
    Ok(Rank {
        class: if reviewable { 1 } else { 2 },
        sdk,
        age_bucket: age,
        staleness: -stale,
        usage,
    })
}

fn compare(a: &Rank, b: &Rank) -> Ordering {
    a.class
        .cmp(&b.class)
        .then(a.sdk.cmp(&b.sdk))
        .then(cmp_f64(a.age_bucket, b.age_bucket))
        .then(cmp_f64(a.staleness, b.staleness))
        .then(cmp_f64(a.usage, b.usage))
}

fn op_ordered(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let now = clock(request)?;
    let rows = match request.get("rows") {
        Some(Value::Array(rows)) => rows,
        _ => return Err(invalid("rows must be a list")),
    };
    let empty = Map::new();
    let ledger = match request.get("ledger") {
        None | Some(Value::Null) => &empty,
        Some(value) => object(Some(value), "ledger")?,
    };
    let mut items = rows
        .iter()
        .map(|row| {
            let map = object(Some(row), "row")?;
            Ok((row.clone(), rank(map, ledger, now)?))
        })
        .collect::<Result<Vec<_>, OpsError>>()?;
    items.sort_by(|a, b| compare(&a.1, &b.1));

    // The oldest non-SDK reviewable source receives the second review position.
    let ready: Vec<usize> = (0..items.len())
        .filter(|i| items[*i].1.class == 1)
        .collect();
    let aged_age =
        |index: usize| row_age(items[index].0.as_object().expect("checked")).unwrap_or(0.0);
    let aged: Vec<usize> = ready
        .iter()
        .copied()
        .filter(|i| {
            let sdk = items[*i].0.get("sdk_baseline").is_some_and(truthy);
            !sdk && aged_age(*i) >= 48.0
        })
        .collect();
    if !aged.is_empty() && ready.len() >= 2 {
        let oldest = aged
            .iter()
            .copied()
            .reduce(|best, next| {
                if aged_age(next) > aged_age(best) {
                    next
                } else {
                    best
                }
            })
            .expect("non-empty");
        // Python `in` / `remove` compare by value.
        let value = items[oldest].0.clone();
        if !ready.iter().take(2).any(|i| items[*i].0 == value) {
            let at = items
                .iter()
                .position(|item| item.0 == value)
                .expect("present");
            let moved = items.remove(at);
            let positions: Vec<usize> = (0..items.len())
                .filter(|i| items[*i].1.class == 1)
                .collect();
            let target = positions.first().map_or(items.len(), |first| first + 1);
            items.insert(target, moved);
        }
    }
    Ok(Value::Array(
        items.into_iter().map(|(row, _)| row).collect(),
    ))
}

/// Dispatch one scan-budget operation.
pub fn handle_op(op: &str, request: &Map<String, Value>) -> Result<Value, OpsError> {
    match op {
        "input_fingerprint" => op_fingerprint(request),
        "rejection_dedupe" => op_dedupe(request),
        "estimate_scan_requests" => op_estimate(request),
        "decayed_usage" => {
            let entry = request.get("entry").cloned().unwrap_or(Value::Null);
            Ok(json!({"usage": number(decayed_usage(&entry, clock(request)?))}))
        }
        "last_scan_age_hours" => {
            let entry = request.get("entry").cloned().unwrap_or(Value::Null);
            let hours = last_scan_age_hours(&entry, clock(request)?);
            Ok(
                json!({"hours": hours.map_or(Value::Null, number), "never_scanned": hours.is_none()}),
            )
        }
        "record_scan_usage" => op_record(request),
        "queue_row" => op_queue_row(request),
        "ordered_queue" => op_ordered(request),
        _ => Err(invalid("unknown op")),
    }
}
