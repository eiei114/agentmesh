//! Blocked-sweep classification, escalation and human-gate decisions.
//!
//! This crate ports the decision half of the vault's
//! `Scripts/sweep-blocked-issues.py`: scope/digest identity, run stamps,
//! failure signatures, the escalation tier ladder, publication and repair-child
//! recognition, member directives and the human-gate/owner-question templates.
//! The `Sweep` controller, `PUBLICATION_AUTHORITY`, the lane-provisioning and
//! state-writing paths, and every Multica or GitHub read stay out of the crate:
//! the binary takes one request document describing the data Python would have
//! loaded and answers with the value Python would have returned.
//!
//! Timestamps arrive as the ISO-8601 text the controller stores, and are read
//! with the parser in `stamp`, which reproduces `lane_health.parse`'s
//! `datetime.fromisoformat` behaviour. Nothing here reads the clock, the file
//! system, the network or Multica.

mod stamp;

use std::collections::BTreeSet;
use std::sync::LazyLock;

use agentmesh_ops_kit::OpsError;
use regex::Regex;
use serde_json::{json, Map, Number, Value};
use sha2::{Digest, Sha256};
use stamp::Stamp;

/// The issue fields `scope` projects, in Python's order.
const SCOPE_KEYS: [&str; 12] = [
    "id",
    "title",
    "description",
    "project_id",
    "status",
    "assignee_id",
    "assignee_type",
    "metadata",
    "properties",
    "labels",
    "parent_issue_id",
    "duplicate_of",
];

/// `lane_health.TERMINAL`: the statuses a finished run reports.
const TERMINAL: [&str; 5] = ["completed", "failed", "error", "cancelled", "canceled"];

/// `_DIRECTIVE_TAIL`: the softened tail a member may append to a directive.
const DIRECTIVE_TAIL: &str = r"(?:積み|扱い|として|に|で)*(?:して|しといて|しておいて|する|します|お願い(?:します)?|おねがい|ください|下さい|です|でok|ok|でいい|でよい|please)*[\s!！。.、]*";

/// `MEMBER_DIRECTIVES` heads, in Python's order.
const MEMBER_DIRECTIVES: [(&str, &str); 2] = [
    (
        "cancelled",
        r"^\s*(?:キャンセル|取り?消し|不要|中止|cancel(?:led)?)",
    ),
    ("done", r"^\s*(?:完了|done|close|クローズ|閉じて|済み)"),
];

/// `human_gate`'s explicit gate kinds that stay on the human-task list.
const EXPLICIT_HUMAN_KINDS: [&str; 6] = [
    "credentials",
    "payments",
    "physical",
    "legal",
    "tax",
    "account_signup",
];

/// `publication_work`'s gate kinds.
const PUBLICATION_KINDS: [&str; 3] = ["publication", "release", "tag"];

/// `PR_URL`, the pull-request link the sweep reads out of issue metadata.
static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/pull/[1-9]\d*")
        .expect("PR_URL is a valid pattern")
});
/// `publication_work`'s title pattern.
static PUBLICATION_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(release lane|publish|release|tag)\b")
        .expect("publication title pattern is valid")
});
/// `publication_work`'s Japanese authorization wording.
static PUBLICATION_AUTHORIZATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:公開|publish|release|tag).{0,45}(?:許可.{0,8}(?:未|必要|するか)|承認待ち|authorization required)",
    )
    .expect("publication authorization pattern is valid")
});
/// `repair_child`'s title prefix.
static REPAIR_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:Review|Stall) repair: ").expect("repair prefix pattern is valid")
});
/// `human_gate`: account or store sign-up.
static GATE_ACCOUNT_SIGNUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:SNS|App Store|TestFlight|アカウント).{0,24}(?:開設|登録|申請|提出|submission|sign.?up)")
        .expect("account signup pattern is valid")
});
/// `human_gate`: hosted deployment.
static GATE_DEPLOYMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:deploy|production deployment|hosted deployment)\b")
        .expect("deployment pattern is valid")
});
/// `human_gate`: physical device work.
static GATE_DEVICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)実機|physical device|manual qa").expect("device pattern is valid")
});
/// `human_gate`: the device summary that stays agent-doable.
static GATE_DEVICE_SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)整理する|evidence summary|verification plan")
        .expect("device summary pattern is valid")
});
/// `human_gate`: owner-only credentials, payments or legal work.
static GATE_HUMAN_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:human.only|only.{0,15}(?:human|owner)|本人のみ|本人にしか).{0,50}(?:credential|payment|billing|tax|signup|sign.up|税務|認証|課金|法務)")
        .expect("human-only pattern is valid")
});
/// `human_gate`: the blocked reason that names a human gate.
static GATE_REASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:human gate|本人gate).*?(?:credential|payment|billing|tax|税務|認証|課金)")
        .expect("human gate reason pattern is valid")
});

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

fn failed(message: impl Into<String>) -> OpsError {
    OpsError::failed(message)
}

// ---------------------------------------------------------------- Python text

/// Python's `str.isspace()`: Unicode whitespace plus the ASCII information
/// separators `U+001C`-`U+001F`, which `char::is_whitespace` does not cover.
fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()` with no argument.
fn python_strip(text: &str) -> &str {
    text.trim_matches(is_python_space)
}

/// Python truthiness of a JSON value.
fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `repr` of a JSON number: shortest round-trip, `.0` on a whole float.
fn python_number(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        value.to_string()
    } else if let Some(value) = number.as_u64() {
        value.to_string()
    } else if let Some(value) = number.as_f64() {
        python_float(value)
    } else {
        number.to_string()
    }
}

fn python_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let text = format!("{value}");
    match text.split_once('e') {
        Some((mantissa, exponent)) => {
            let (sign, digits) = match exponent.strip_prefix('-') {
                Some(rest) => ('-', rest),
                None => ('+', exponent.strip_prefix('+').unwrap_or(exponent)),
            };
            format!("{mantissa}e{sign}{digits:0>2}")
        }
        None if text.contains('.') => text,
        None => format!("{text}.0"),
    }
}

/// Python `str()` of a scalar, and `repr()` for a container.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => python_number(number),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => python_repr(value),
    }
}

/// Python `repr()` of a container, used where Python calls `str()` on one.
fn python_repr(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(python_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, value)| {
                    format!("{}: {}", python_repr_string(key), python_repr(value))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(text) => python_repr_string(text),
        other => python_str(other),
    }
}

/// Python `repr()` of a string: single quotes unless the text has one and no
/// double quote, with control characters escaped.
fn python_repr_string(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `json.dumps(value, ensure_ascii=False)` with `sort_keys=True`.
///
/// `serde_json` keeps object keys sorted, so this text matches Python for the
/// strings, integers, booleans and structures `digest` is given. Floats follow
/// Python's shortest representation (`.0` on a whole value, `e+NN` with at
/// least two exponent digits); the fixtures do not cover the values where the
/// two shortest-form printers still disagree.
fn python_dumps(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(python_dumps)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, item)| format!("{}: {}", json_string(key), python_dumps(item)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Null => "null".to_owned(),
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(number) => python_number(number),
        Value::String(text) => json_string(text),
    }
}

/// Python `json.dumps` string escaping with `ensure_ascii=False`.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Python `int()` of a metadata count.
fn python_int(value: &Value) -> Result<i64, OpsError> {
    match value {
        Value::Bool(flag) => Ok(i64::from(*flag)),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(value)
            } else if let Some(value) = number.as_u64() {
                i64::try_from(value).map_err(|_| failed("count does not fit an integer"))
            } else {
                let value = number.as_f64().unwrap_or_default();
                if !value.is_finite() {
                    return Err(failed("count is not a finite number"));
                }
                Ok(value.trunc() as i64)
            }
        }
        Value::String(text) => {
            let text = python_strip(text);
            let (sign, digits) = match text.strip_prefix('-') {
                Some(rest) => (-1, rest),
                None => (1, text.strip_prefix('+').unwrap_or(text)),
            };
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(failed("count is not an integer literal"));
            }
            digits
                .parse::<i64>()
                .map(|value| sign * value)
                .map_err(|_| failed("count is not an integer literal"))
        }
        _ => Err(failed("count is not an integer")),
    }
}

// ------------------------------------------------------------- issue metadata

/// Python `parse_metadata_value`, which unwraps the JSON text some fields carry.
fn parse_metadata_value(value: &Value) -> Value {
    let Value::String(text) = value else {
        return value.clone();
    };
    let text = python_strip(text);
    if text.is_empty() {
        return Value::String(text.to_owned());
    }
    if text == "true" {
        return Value::Bool(true);
    }
    if text == "false" {
        return Value::Bool(false);
    }
    if (text.starts_with('"') && text.ends_with('"'))
        || text.starts_with('[')
        || text.starts_with('{')
    {
        return serde_json::from_str(text).unwrap_or_else(|_| value.clone());
    }
    value.clone()
}

/// The issue object a wire value projects, following Python's `issue["issue"]`
/// unwrapping.
fn issue_object(value: &Value) -> Result<&Map<String, Value>, OpsError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    match object.get("issue") {
        Some(Value::Object(inner)) => Ok(inner),
        _ => Ok(object),
    }
}

/// Python `metadata(issue, key, None)`.
fn metadata(issue: &Value, key: &str) -> Result<Value, OpsError> {
    let object = issue_object(issue)?;
    let raw = object
        .get("metadata")
        .map_or(Value::Null, parse_metadata_value);
    let Value::Object(map) = raw else {
        return Ok(Value::Null);
    };
    Ok(map.get(key).map_or(Value::Null, parse_metadata_value))
}

/// Python's `issue.get("metadata") or {}` for the functions that read the raw
/// dict instead of going through `metadata`.
fn raw_metadata(issue: &Value) -> Result<Map<String, Value>, OpsError> {
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    match object.get("metadata") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err(failed("issue metadata is not an object")),
    }
}

/// A text field of the raw metadata dict, as Python's `str(md.get(key) or "")`.
fn raw_text(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(value) if python_truthy(value) => python_str(value),
        _ => String::new(),
    }
}

// -------------------------------------------------------------------- identity

/// SHA-256 over Python's `json.dumps(value, sort_keys=True, ensure_ascii=False)`.
fn digest(value: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(python_dumps(value).as_bytes());
    let bytes = hasher.finalize();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The sorted, deep-copied scope projection over `SCOPE_KEYS`.
fn scope(issue: &Value) -> Result<Value, OpsError> {
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    let mut out = Map::new();
    for key in SCOPE_KEYS {
        out.insert(
            key.to_owned(),
            object.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    Ok(Value::Object(out))
}

/// `lane_health.TERMINAL` membership.
fn is_terminal(status: Option<&Value>) -> bool {
    status
        .and_then(Value::as_str)
        .is_some_and(|status| TERMINAL.contains(&status))
}

/// `stamp(run)`: the parsed terminal timestamp, or `datetime.min` in UTC.
fn stamp(run: &Value) -> Result<Stamp, OpsError> {
    let object = run
        .as_object()
        .ok_or_else(|| invalid("run must be an object"))?;
    let chosen = match object.get("completed_at") {
        Some(value) if python_truthy(value) => value.clone(),
        _ => object.get("created_at").cloned().unwrap_or(Value::Null),
    };
    Ok(stamp::parse(&python_str(&chosen))
        .filter(|parsed| parsed.aware())
        .unwrap_or_else(Stamp::utc_minimum))
}

/// `latest(runs)`: the first run with the greatest stamp among terminal runs.
fn latest(runs: &Value) -> Result<Value, OpsError> {
    let items = runs
        .as_array()
        .ok_or_else(|| invalid("runs must be an array"))?;
    let mut best: Option<(i128, &Value)> = None;
    for run in items {
        if !is_terminal(run.get("status")) {
            continue;
        }
        let candidate = stamp(run)?;
        if best.is_none_or(|(current, _)| candidate.micros > current) {
            best = Some((candidate.micros, run));
        }
    }
    Ok(best.map_or(Value::Null, |(_, run)| run.clone()))
}

/// `urls(issue)`: every pull-request link the three metadata keys carry.
fn urls(issue: &Value) -> Result<Value, OpsError> {
    let mut joined = String::new();
    for key in ["pr_url", "source_pr_url", "repair_artifact_url"] {
        if !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(&python_str(&metadata(issue, key)?));
    }
    let found: BTreeSet<&str> = PR_URL
        .find_iter(&joined)
        .map(|capture| capture.as_str())
        .collect();
    Ok(Value::Array(
        found.into_iter().map(|url| json!(url)).collect(),
    ))
}

/// `failure_signature(snap, kind)`: the 24-character cause identity.
fn failure_signature(snap: &Value, kind: &str) -> Result<String, OpsError> {
    let object = snap
        .as_object()
        .ok_or_else(|| invalid("snap must be an object"))?;
    let issue = object
        .get("issue")
        .ok_or_else(|| invalid("snap.issue is missing"))?;
    let prs = object
        .get("prs")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("snap.prs must be an array"))?;
    let mut links = Vec::with_capacity(prs.len());
    for pr in prs {
        links.push(
            pr.get("url")
                .cloned()
                .ok_or_else(|| invalid("snap.prs entry has no url"))?,
        );
    }
    let payload = json!({
        "kind": kind,
        "task": metadata(issue, "task_kind")?,
        "prs": Value::Array(links),
    });
    Ok(digest(&payload)[..24].to_owned())
}

// ----------------------------------------------------------------- escalation

/// `escalation(state, signature, runs, now, cooldown_hours)`.
///
/// Answers `tier`, the hold reason (or `null`) and the per-tier failure counts.
fn escalation(
    state: &Value,
    signature: &str,
    runs: &Value,
    now: &str,
    cooldown_hours: f64,
) -> Result<Value, OpsError> {
    let state = state
        .as_object()
        .ok_or_else(|| invalid("state must be an object"))?;
    let run_items = runs
        .as_array()
        .ok_or_else(|| invalid("runs must be an array"))?;
    let now = stamp::parse(now).ok_or_else(|| invalid("now is not a timestamp"))?;
    let attempts = match state.get("attempts") {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            let mut matching = Vec::new();
            for attempt in items {
                let value = attempt
                    .get("signature")
                    .ok_or_else(|| invalid("attempt has no signature"))?;
                if value.as_str() == Some(signature) {
                    matching.push(attempt);
                }
            }
            matching
        }
        Some(_) => return Err(invalid("state.attempts must be an array")),
    };
    let legacy = match state.get("legacy_attempts") {
        None => 0,
        Some(value) => python_int(value)?,
    };
    // Back in blocked even if the model turn completed.
    let mut failures = [legacy.min(2), 0, 0];
    let mut used: Vec<Value> = Vec::new();
    for attempt in &attempts {
        let tier = attempt_tier(attempt)?;
        let agent_id = attempt
            .get("agent_id")
            .cloned()
            .ok_or_else(|| invalid("attempt has no agent_id"))?;
        let at = attempt
            .get("at")
            .ok_or_else(|| invalid("attempt has no at"))?;
        let at =
            stamp::parse(&python_str(at)).ok_or_else(|| failed("attempt at is not a timestamp"))?;
        let before = attempt
            .get("before_runs")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("attempt.before_runs must be an array"))?;
        let mut earliest: Option<(i128, &Value)> = None;
        for run in run_items {
            let id = run.get("id").cloned().unwrap_or(Value::Null);
            if before.contains(&id) || run.get("agent_id") != Some(&agent_id) {
                continue;
            }
            let parsed = stamp(run)?;
            match parsed.at_or_after(at) {
                None => return Err(failed("a naive and an aware timestamp cannot be compared")),
                Some(true) => {}
                Some(false) => continue,
            }
            if !is_terminal(run.get("status")) || used.contains(&id) {
                continue;
            }
            if earliest.is_none_or(|(current, _)| parsed.micros < current) {
                earliest = Some((parsed.micros, run));
            }
        }
        let Some((_, run)) = earliest else {
            // No accepted dispatch/result yet. Never spend two attempts by polling.
            return Ok(json!({
                "tier": tier,
                "hold": "awaiting_dispatch_or_result",
                "failures": failures,
            }));
        };
        used.push(id_of(run));
        failures[tier] += 1;
    }
    if failures[2] >= 2 {
        return Ok(json!({
            "tier": 2,
            "hold": "strongest_lane_failed_twice",
            "failures": failures,
        }));
    }
    if let Some(last) = state.get("resumed_at").filter(|value| python_truthy(value)) {
        let last = stamp::parse(&python_str(last))
            .ok_or_else(|| failed("resumed_at is not a timestamp"))?;
        if last.aware() != now.aware() {
            return Err(failed("a naive and an aware timestamp cannot be compared"));
        }
        let cooldown = (cooldown_hours * 3_600_000_000.0).round() as i128;
        if now.micros - last.micros < cooldown {
            let mut tier = 0;
            if let Some(attempt) = attempts.last() {
                tier = attempt_tier(attempt)?;
            }
            return Ok(json!({
                "tier": tier,
                "hold": "resume_cooldown",
                "failures": failures,
            }));
        }
    }
    let tier = if failures[1] >= 2 || failures[2] != 0 {
        2
    } else if failures[0] >= 2 || failures[1] != 0 {
        1
    } else {
        0
    };
    Ok(json!({ "tier": tier, "hold": Value::Null, "failures": failures }))
}

/// A run's id, as Python's `run["id"]` reads it.
fn id_of(run: &Value) -> Value {
    run.get("id").cloned().unwrap_or(Value::Null)
}

/// `attempt["tier"]` as a failure-counter index.
fn attempt_tier(attempt: &Value) -> Result<usize, OpsError> {
    let tier = attempt
        .get("tier")
        .ok_or_else(|| invalid("attempt has no tier"))
        .and_then(python_int)?;
    usize::try_from(tier)
        .ok()
        .filter(|tier| *tier <= 2)
        .ok_or_else(|| failed("attempt tier is out of range"))
}

// ------------------------------------------------------- publication and repair

/// `publication_work(issue)`: a publication, release or tag gate.
fn publication_work(issue: &Value) -> Result<bool, OpsError> {
    let md = raw_metadata(issue)?;
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    if md
        .get("blocked_gate_kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| PUBLICATION_KINDS.contains(&kind))
    {
        return Ok(true);
    }
    if PUBLICATION_TITLE.is_match(&raw_text(object, "title")) {
        return Ok(true);
    }
    let action_and_reason = format!(
        "{} {}",
        raw_text(&md, "next_owner_action"),
        raw_text(&md, "blocked_reason")
    );
    Ok(PUBLICATION_AUTHORIZATION.is_match(&action_and_reason))
}

/// `repair_child(issue)`: a managed review-fix or stall-repair child issue.
fn repair_child(issue: &Value) -> Result<bool, OpsError> {
    let md = raw_metadata(issue)?;
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    if md.get("task_kind").and_then(Value::as_str) == Some("review_fix") {
        return Ok(true);
    }
    let key = raw_text(&md, "dedupe_key");
    if key.starts_with("managed-review-fix:") || key.starts_with("flow-stall-repair") {
        return Ok(true);
    }
    Ok(REPAIR_PREFIX.is_match(&raw_text(object, "title")))
}

// --------------------------------------------------------- member and gate text

/// `member_directive(comments)`: the owner's explicit done/cancel instruction,
/// when it is the latest comment.
fn member_directive(comments: &Value) -> Result<Value, OpsError> {
    let items: &[Value] = match comments {
        Value::Null => &[],
        Value::Array(items) => items,
        _ => return Err(invalid("comments must be an array")),
    };
    let mut ordered: Vec<&Value> = Vec::new();
    for comment in items {
        if comment.as_object().is_none() {
            return Err(invalid("comment must be an object"));
        }
        match comment.get("created_at") {
            Some(value) if python_truthy(value) => ordered.push(comment),
            _ => {}
        }
    }
    // Python sorts by `str(created_at)`, so this is a text order, not a time one.
    ordered.sort_by_key(|comment| python_str(&comment["created_at"]));
    let Some(latest) = ordered.last() else {
        return Ok(Value::Null);
    };
    if latest.get("author_type").and_then(Value::as_str) != Some("member") {
        return Ok(Value::Null);
    }
    let content = latest.get("content").filter(|value| python_truthy(value));
    let content = content
        .or_else(|| latest.get("body").filter(|value| python_truthy(value)))
        .map_or_else(String::new, python_str);
    let text = python_strip(&content);
    if text.is_empty()
        || text.chars().count() > 80
        || text.starts_with('{')
        || text.starts_with('[')
        || text.starts_with("<!--")
    {
        return Ok(Value::Null);
    }
    for (status, head) in MEMBER_DIRECTIVES {
        // Python compiles both heads with `re.I`, so the flag must also cover the
        // `ok` / `please` words inside `_DIRECTIVE_TAIL`.
        let pattern = format!("(?i){head}{DIRECTIVE_TAIL}$");
        let Ok(pattern) = Regex::new(&pattern) else {
            return Err(failed("member directive pattern is invalid"));
        };
        if pattern.is_match(text) {
            return Ok(json!({ "status": status, "comment_id": id_of(latest) }));
        }
    }
    Ok(Value::Null)
}

/// `human_gate(issue, comments)`: the kind of work only the member can do.
///
/// `comments` is accepted for parity with the Python signature and never read.
fn human_gate(issue: &Value, _comments: &Value) -> Result<Value, OpsError> {
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    let md = raw_metadata(issue)?;
    let title = raw_text(object, "title");
    let action = raw_text(&md, "next_owner_action");
    let reason = raw_text(&md, "blocked_reason");
    let explicit = md
        .get("blocked_gate_kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if EXPLICIT_HUMAN_KINDS.contains(&explicit) {
        return Ok(json!(explicit));
    }
    if GATE_ACCOUNT_SIGNUP.is_match(&title) {
        return Ok(json!("account_signup"));
    }
    if ["production", "production_deployment", "hosted_deployment"].contains(&explicit)
        || GATE_DEPLOYMENT.is_match(&title)
    {
        return Ok(json!("hosted_production_deployment"));
    }
    if GATE_DEVICE.is_match(&title) && !GATE_DEVICE_SUMMARY.is_match(&title) {
        return Ok(json!("physical"));
    }
    if GATE_HUMAN_ONLY.is_match(&format!("{title} {action} {reason}"))
        || GATE_REASON.is_match(&reason)
    {
        return Ok(json!("credentials_or_payments"));
    }
    Ok(Value::Null)
}

/// `owner_question(issue, kind)`: the Japanese question the owner list shows.
fn owner_question(issue: &Value, kind: &str) -> Result<String, OpsError> {
    let explicit = metadata(issue, "owner_decision_question")?;
    if python_truthy(&explicit) {
        let text = python_str(&explicit);
        let first_line = text.split('\n').next().unwrap_or_default();
        return Ok(first_line.chars().take(900).collect());
    }
    let object = issue
        .as_object()
        .ok_or_else(|| invalid("issue must be an object"))?;
    let title = match object.get("title").filter(|value| python_truthy(value)) {
        Some(value) => python_str(value),
        None => match object
            .get("identifier")
            .filter(|value| python_truthy(value))
        {
            Some(value) => python_str(value),
            None => "None".to_owned(),
        },
    };
    let action = metadata(issue, "next_owner_action")?;
    let action = if python_truthy(&action) {
        python_str(&action)
    } else {
        String::new()
    };
    let first = action
        .split('\n')
        .next()
        .unwrap_or_default()
        .split('。')
        .next()
        .unwrap_or_default()
        .split(". ")
        .next()
        .unwrap_or_default()
        .trim_end_matches(['.', '。', '?', '？']);
    if kind == "physical" {
        return Ok(format!(
            "「{title}」の実機確認を行い、確認結果を提供できますか？"
        ));
    }
    if kind.starts_with("credentials") {
        return Ok(format!(
            "「{title}」の本人対応を完了し、完了記録を残せますか？"
        ));
    }
    if kind == "publication" && !first.is_empty() {
        return Ok(format!("{first}？"));
    }
    Ok(format!(
        "「{title}」について、{kind}の判断・対応をどうしますか？"
    ))
}

// ------------------------------------------------------------------ dispatch

/// Handle one parsed request document.
///
/// The request's `op` selects the ported function:
///
/// | `op` | reads | answers |
/// |---|---|---|
/// | `digest` | `value` | the SHA-256 hex digest |
/// | `scope` | `issue` | the `SCOPE_KEYS` projection |
/// | `stamp` | `run` | the run's stamp, as `datetime.isoformat()` |
/// | `latest` | `runs` | the latest terminal run, or `null` |
/// | `urls` | `issue` | the sorted pull-request links |
/// | `failure_signature` | `snap`, `kind` | the 24-character signature |
/// | `escalation` | `state`, `signature`, `runs`, `now`, `cooldown_hours` | `tier`, `hold`, `failures` |
/// | `publication_work` | `issue` | a boolean |
/// | `repair_child` | `issue` | a boolean |
/// | `member_directive` | `comments` | `status`/`comment_id`, or `null` |
/// | `human_gate` | `issue` | the gate kind, or `null` |
/// | `owner_question` | `issue`, `kind` | the question text |
///
/// # Errors
///
/// `invalid_request` when the document is missing a field the ported function
/// reads, and `failed` where the Python function would raise.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let field = |name: &str| {
        request
            .get(name)
            .cloned()
            .ok_or_else(|| invalid(format!("{name} is missing")))
    };
    let text_field = |name: &str| {
        request
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid(format!("{name} must be a string")))
    };
    match request.get("op").and_then(Value::as_str) {
        Some("digest") => Ok(Value::String(digest(&field("value")?))),
        Some("scope") => scope(&field("issue")?),
        Some("stamp") => Ok(Value::String(stamp(&field("run")?)?.isoformat())),
        Some("latest") => latest(&field("runs")?),
        Some("urls") => urls(&field("issue")?),
        Some("failure_signature") => Ok(Value::String(failure_signature(
            &field("snap")?,
            &text_field("kind")?,
        )?)),
        Some("escalation") => {
            let cooldown = match request.get("cooldown_hours") {
                None => 6.0,
                Some(value) => value
                    .as_f64()
                    .ok_or_else(|| invalid("cooldown_hours must be a number"))?,
            };
            escalation(
                &field("state")?,
                &text_field("signature")?,
                &field("runs")?,
                &text_field("now")?,
                cooldown,
            )
        }
        Some("publication_work") => Ok(Value::Bool(publication_work(&field("issue")?)?)),
        Some("repair_child") => Ok(Value::Bool(repair_child(&field("issue")?)?)),
        Some("member_directive") => member_directive(&field("comments")?),
        Some("human_gate") => human_gate(
            &field("issue")?,
            &request.get("comments").cloned().unwrap_or(Value::Null),
        ),
        Some("owner_question") => Ok(Value::String(owner_question(
            &field("issue")?,
            &text_field("kind")?,
        )?)),
        _ => Err(invalid("unknown sweep operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(extra: Value) -> Value {
        let mut base = json!({
            "id": "i1",
            "identifier": "DOT-i1",
            "title": "Implement bounded tests",
            "description": "Acceptance: tests pass.",
            "project_id": "legacy",
            "status": "blocked",
            "assignee_id": "free",
            "assignee_type": "agent",
            "metadata": {
                "work_owner": "ai",
                "task_kind": "implementation",
                "next_owner_action": "Run existing regression and fix this one failure.",
                "blocked_reason": "証拠不足E: admission/lease evidence missing; no publish or paid activation.",
            },
        });
        if let Some(object) = extra.as_object() {
            for (key, value) in object {
                base[key] = value.clone();
            }
        }
        base
    }

    fn run_at(id: &str, agent: &str, completed: &str) -> Value {
        json!({
            "id": id,
            "agent_id": agent,
            "status": "completed",
            "created_at": completed,
            "completed_at": completed,
        })
    }

    #[test]
    fn python_dumps_matches_python_text() {
        assert_eq!(
            python_dumps(&json!({"b": 1, "a": [true, null, "x"]})),
            r#"{"a": [true, null, "x"], "b": 1}"#
        );
        assert_eq!(
            python_dumps(&json!({"a": "é", "B": 1})),
            "{\"B\": 1, \"a\": \"é\"}"
        );
        assert_eq!(
            digest(&json!({})),
            "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
        );
    }

    #[test]
    fn scope_keeps_every_key() {
        let projected = scope(&issue(json!({}))).unwrap();
        let object = projected.as_object().unwrap();
        assert_eq!(object.len(), SCOPE_KEYS.len());
        assert_eq!(object.get("duplicate_of"), Some(&Value::Null));
        assert_eq!(object.get("status"), Some(&json!("blocked")));
    }

    #[test]
    fn stamp_falls_back_for_naive_and_missing_timestamps() {
        assert_eq!(
            stamp(&json!({"created_at": "2026-11-18T01:00:00"}))
                .unwrap()
                .isoformat(),
            "0001-01-01T00:00:00+00:00"
        );
        assert_eq!(
            stamp(&json!({})).unwrap().isoformat(),
            "0001-01-01T00:00:00+00:00"
        );
        assert_eq!(
            stamp(&json!({"completed_at": "", "created_at": "2026-11-18T01:00:00Z"}))
                .unwrap()
                .isoformat(),
            "2026-11-18T01:00:00+00:00"
        );
    }

    #[test]
    fn latest_prefers_the_greatest_stamp_and_skips_live_runs() {
        let runs = json!([
            {"id": "old", "status": "completed", "completed_at": "2026-11-18T01:00:00Z"},
            {"id": "live", "status": "running", "completed_at": "2026-11-18T09:00:00Z"},
            {"id": "new", "status": "failed", "completed_at": "2026-11-18T05:00:00Z"},
        ]);
        assert_eq!(latest(&runs).unwrap()["id"], json!("new"));
        assert_eq!(latest(&json!([])).unwrap(), Value::Null);
        assert_eq!(
            latest(&json!([{"id": "live", "status": "running"}])).unwrap(),
            Value::Null
        );
    }

    #[test]
    fn failure_signature_ignores_volatile_fields() {
        let first = json!({
            "issue": issue(json!({})),
            "prs": [{"url": "https://github.com/eiei114/example/pull/42"}],
            "comments": [{"id": "c1"}],
        });
        let mut second = first.clone();
        second["issue"]["assignee_id"] = json!("someone-else");
        second["comments"] = json!([{"id": "c2"}]);
        let a = failure_signature(&first, "evidence_missing").unwrap();
        let b = failure_signature(&second, "evidence_missing").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 24);
        assert_ne!(a, failure_signature(&first, "review_blocked").unwrap());
    }

    #[test]
    fn escalation_walks_the_tier_ladder() {
        let now = "2026-11-18T04:00:00+00:00";
        // (attempt at, the run that answers it); both precede `now`.
        let steps = [
            ("2026-11-16T22:00:00+00:00", "2026-11-16T23:00:00+00:00", 0),
            ("2026-11-17T00:00:00+00:00", "2026-11-17T01:00:00+00:00", 0),
            ("2026-11-17T02:00:00+00:00", "2026-11-17T03:00:00+00:00", 1),
            ("2026-11-17T04:00:00+00:00", "2026-11-17T05:00:00+00:00", 1),
            ("2026-11-17T06:00:00+00:00", "2026-11-17T07:00:00+00:00", 2),
            ("2026-11-17T08:00:00+00:00", "2026-11-17T09:00:00+00:00", 2),
        ];
        let mut state = json!({"attempts": []});
        let mut runs: Vec<Value> = Vec::new();
        for (index, (at, completed, expected)) in steps.into_iter().enumerate() {
            let answer = escalation(&state, "same", &json!(runs), now, 6.0).unwrap();
            assert_eq!(answer["tier"], json!(expected));
            assert_eq!(answer["hold"], Value::Null);
            let tier = answer["tier"].as_i64().unwrap();
            state["attempts"].as_array_mut().unwrap().push(json!({
                "signature": "same",
                "tier": tier,
                "agent_id": "a",
                "at": at,
                "before_runs": runs.iter().map(id_of).collect::<Vec<_>>(),
            }));
            runs.push(run_at(&index.to_string(), "a", completed));
        }
        let answer = escalation(&state, "same", &json!(runs), now, 6.0).unwrap();
        assert_eq!(answer["tier"], json!(2));
        assert_eq!(answer["hold"], json!("strongest_lane_failed_twice"));
        assert_eq!(answer["failures"], json!([2, 2, 2]));
    }

    #[test]
    fn escalation_holds_without_a_new_result_and_during_cooldown() {
        let now = "2026-11-18T04:00:00+00:00";
        let state = json!({"attempts": [{
            "signature": "same", "tier": 0, "agent_id": "a",
            "at": "2026-11-18T03:00:00+00:00", "before_runs": [],
        }]});
        let answer = escalation(&state, "same", &json!([]), now, 6.0).unwrap();
        assert_eq!(answer["hold"], json!("awaiting_dispatch_or_result"));
        assert_eq!(answer["tier"], json!(0));
        let resumed = json!({
            "resumed_at": "2026-11-18T03:00:00+00:00",
            "attempts": [{
                "signature": "same", "tier": 0, "agent_id": "a",
                "at": "2026-11-18T03:00:00+00:00", "before_runs": [],
            }],
        });
        let result = escalation(
            &resumed,
            "same",
            &json!([run_at("late", "a", "2026-11-18T03:30:00+00:00")]),
            now,
            6.0,
        )
        .unwrap();
        assert_eq!(result["hold"], json!("resume_cooldown"));
        assert_eq!(result["failures"], json!([1, 0, 0]));
    }

    #[test]
    fn escalation_carries_the_legacy_lifetime_budget() {
        let state = json!({"legacy_attempts": 5, "attempts": []});
        let answer =
            escalation(&state, "same", &json!([]), "2026-11-18T04:00:00+00:00", 6.0).unwrap();
        assert_eq!(answer["tier"], json!(1));
        assert_eq!(answer["failures"], json!([2, 0, 0]));
    }

    #[test]
    fn escalation_ignores_another_signature() {
        let state = json!({"legacy_attempts": 2, "attempts": []});
        let answer =
            escalation(&state, "new", &json!([]), "2026-11-18T04:00:00+00:00", 6.0).unwrap();
        assert_eq!(answer["tier"], json!(1));
        // The lifetime budget is not signature-scoped, exactly like Python.
        assert_eq!(answer["failures"], json!([2, 0, 0]));
    }

    #[test]
    fn publication_work_reads_the_gate_the_title_and_the_authorization() {
        assert!(publication_work(&issue(
            json!({"metadata": {"blocked_gate_kind": "release"}})
        ))
        .unwrap());
        assert!(publication_work(&json!({"title": "Publish v0.2.0"})).unwrap());
        assert!(publication_work(&issue(json!({
            "metadata": {"next_owner_action": "公開の許可が必要です"}
        })))
        .unwrap());
        assert!(!publication_work(&issue(json!({}))).unwrap());
    }

    #[test]
    fn repair_child_recognises_every_managed_shape() {
        let with = |metadata: Value| issue(json!({ "metadata": metadata }));
        assert!(repair_child(&with(json!({"task_kind": "review_fix"}))).unwrap());
        assert!(repair_child(&with(json!({"dedupe_key": "managed-review-fix:i1"}))).unwrap());
        assert!(repair_child(&with(json!({"dedupe_key": "flow-stall-repair:i1"}))).unwrap());
        assert!(repair_child(&json!({"title": "Review repair: DOT-source 1234abcd"})).unwrap());
        assert!(repair_child(&json!({"title": "Stall repair: DOT-source"})).unwrap());
        assert!(!repair_child(&with(json!({"dedupe_key": "other"}))).unwrap());
    }

    #[test]
    fn member_directive_reads_only_a_latest_short_member_comment() {
        let directive = member_directive(&json!([
            {"id": "c1", "author_type": "agent", "created_at": "2026-11-18T01:00:00Z",
             "content": "blocked: evidence missing"},
            {"id": "c2", "author_type": "member", "created_at": "2026-11-18T02:00:00Z",
             "content": "完了積みにして"},
        ]))
        .unwrap();
        assert_eq!(directive["status"], json!("done"));
        assert_eq!(directive["comment_id"], json!("c2"));
        let prose = member_directive(&json!([{
            "id": "c3", "author_type": "member", "created_at": "2026-11-18T02:00:00Z",
            "content": "完了条件をもう一度確認してから、必要なら証拠を追加して再レビューに出してください。急ぎではありません。理由は後で書きます。",
        }]))
        .unwrap();
        assert_eq!(prose, Value::Null);
        let api_body = member_directive(&json!([{
            "id": "c4", "author_type": "member", "created_at": "2026-11-18T02:00:00Z",
            "content": "{\"status\":\"done\"}",
        }]))
        .unwrap();
        assert_eq!(api_body, Value::Null);
    }

    #[test]
    fn human_gate_covers_every_explicit_kind_and_the_title_regexes() {
        for kind in EXPLICIT_HUMAN_KINDS {
            assert_eq!(
                human_gate(
                    &issue(json!({"metadata": {"blocked_gate_kind": kind}})),
                    &json!([])
                )
                .unwrap(),
                json!(kind)
            );
        }
        assert_eq!(
            human_gate(&json!({"title": "TestFlight アカウント登録"}), &json!([])).unwrap(),
            json!("account_signup")
        );
        assert_eq!(
            human_gate(
                &json!({"title": "Deploy agentmesh to production"}),
                &json!([])
            )
            .unwrap(),
            json!("hosted_production_deployment")
        );
        assert_eq!(
            human_gate(
                &json!({"title": "TidePool: iOS実機の実音を受け入れ確認する"}),
                &json!([])
            )
            .unwrap(),
            json!("physical")
        );
        assert_eq!(
            human_gate(
                &json!({"title": "TidePool: iOS完成証拠と実機未確認項目を整理する"}),
                &json!([])
            )
            .unwrap(),
            Value::Null
        );
        assert_eq!(
            human_gate(
                &issue(
                    json!({"metadata": {"blocked_reason": "Human gate: credentials not available"}})
                ),
                &json!([])
            )
            .unwrap(),
            json!("credentials_or_payments")
        );
    }

    #[test]
    fn owner_question_uses_the_japanese_templates() {
        let target = issue(json!({}));
        assert_eq!(
            owner_question(&target, "physical").unwrap(),
            "「Implement bounded tests」の実機確認を行い、確認結果を提供できますか？"
        );
        assert_eq!(
            owner_question(&target, "credentials_or_payments").unwrap(),
            "「Implement bounded tests」の本人対応を完了し、完了記録を残せますか？"
        );
        assert_eq!(
            owner_question(&target, "publication").unwrap(),
            "Run existing regression and fix this one failure？"
        );
        assert_eq!(
            owner_question(&target, "other").unwrap(),
            "「Implement bounded tests」について、otherの判断・対応をどうしますか？"
        );
        let explicit = issue(json!({
            "metadata": {"owner_decision_question": "Which lane?\nMore detail."}
        }));
        assert_eq!(
            owner_question(&explicit, "physical").unwrap(),
            "Which lane?"
        );
    }

    #[test]
    fn unknown_operation_is_an_invalid_request() {
        let error = handle_request(json!({"op": "nope"})).unwrap_err();
        assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
    }
}
