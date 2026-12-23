//! Qoder dispatch planning core (unstable).
//!
//! This crate ports the pure decision core of the vault's `qoder-dispatch.py`:
//! `ACTIVE`, `FAILED`, `SETTLED`, `rows`, `unwrap`, `parse_time`, `off_peak`,
//! `qoder_runs`, `qoder_result`, `paid_pools_walled` and `plan`. Python remains
//! authoritative until a separate owner decision switches the workflow.
//!
//! The crate is pure: no file, clock, process, network or Multica call. A
//! request carries the config, the explicit `now`, the balancer state text and
//! every API response the vault wrapper already fetched. `apply` (the
//! `issue metadata set`, `issue assign`, `issue cancel-task` and `issue status`
//! mutations), `main`, the state lock, the tick ledger and the config and
//! balancer-state file reads stay in Python. No live mutation is exposed.
//!
//! The Python module matches `QODER_RESULT\**\s*:\s*`?([a-z_]+)` with `re`;
//! the pattern is reproduced by hand so the crate adds no regex dependency.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use time::{Date, Month};

/// `ACTIVE`: run statuses that mean Qoder is still working.
const ACTIVE: [&str; 7] = [
    "queued",
    "pending",
    "running",
    "in_progress",
    "starting",
    "dispatched",
    "waiting_for_resources",
];
/// `FAILED`: run statuses that mean Qoder produced nothing.
const FAILED: [&str; 5] = ["failed", "error", "cancelled", "canceled", "timed_out"];
/// `SETTLED`: source statuses that no longer need Qoder.
const SETTLED: [&str; 9] = [
    "qoder_patch",
    "started_2",
    "started_3",
    "merge",
    "started_4",
    "done",
    "cancelled",
    "blocked",
    "backlog",
];

const MALFORMED: &str = "request must be a JSON object";
const MICROS_PER_SECOND: i128 = 1_000_000;

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

/// Python's `str.isspace()` (and `\s` for `str` patterns): Rust's
/// `char::is_whitespace` plus the separators `\x1c`-`\x1f`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn truthy_opt(value: Option<&Value>) -> bool {
    value.is_some_and(truthy)
}

/// Python `str(value)` for the scalars an API response carries. An array or
/// object is rejected: Python would print its `repr`, which is not reproduced.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) => {
            if number.is_f64() {
                let float = number.as_f64().unwrap_or(0.0);
                if float.is_finite() && float.fract() == 0.0 && float.abs() < 1e16 {
                    Ok(format!("{float:.1}"))
                } else {
                    Ok(float.to_string())
                }
            } else {
                Ok(number.to_string())
            }
        }
        Value::String(text) => Ok(text.clone()),
        Value::Array(_) | Value::Object(_) => {
            Err(invalid("a list or object cannot be used as text"))
        }
    }
}

/// `str(value or "")`.
fn py_str_or_empty(value: Option<&Value>) -> Result<String, OpsError> {
    match value {
        Some(value) if truthy(value) => py_str(value),
        _ => Ok(String::new()),
    }
}

/// `rows(raw, key)`: the list a response carries under `key` (or `items`).
/// Anything that is not a list yields no rows. Rows that are not objects are
/// skipped (Python would raise on them).
fn rows<'a>(raw: &'a Value, key: &str) -> Vec<&'a Map<String, Value>> {
    let list = match raw {
        Value::Object(map) => match map.get(key) {
            Some(value) => value,
            None => map.get("items").unwrap_or(&Value::Null),
        },
        other => other,
    };
    match list {
        Value::Array(items) => items.iter().filter_map(Value::as_object).collect(),
        _ => Vec::new(),
    }
}

/// `unwrap(raw, key)`: `raw[key]` for an object that has it, else the object,
/// else `{}`. A non-object result is an empty object.
fn unwrap<'a>(raw: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    match raw {
        Value::Object(map) => map.get(key).unwrap_or(raw).as_object(),
        _ => None,
    }
}

/// A parsed timezone-aware instant.
#[derive(Debug, Clone, Copy)]
struct Instant {
    /// Microseconds since the Unix epoch, in UTC.
    micros: i128,
    /// Hour of day in the instant's own offset (Python's `datetime.hour`).
    hour: u8,
}

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_u32, |acc, d| {
        acc.checked_mul(10)?.checked_add(u32::from(d - b'0'))
    })
}

/// Offset seconds from `+HH`, `+HH:MM`, `+HHMM`, `+HH:MM:SS` or `+HHMMSS`.
fn parse_offset(text: &[u8]) -> Option<i64> {
    let (sign, rest) = match text.split_first()? {
        (b'+', rest) => (1_i64, rest),
        (b'-', rest) => (-1_i64, rest),
        _ => return None,
    };
    let compact: Vec<u8> = if rest.contains(&b':') {
        let parts: Vec<&[u8]> = rest.split(|b| *b == b':').collect();
        if parts.len() > 3 || parts.iter().any(|part| part.len() != 2) {
            return None;
        }
        parts.concat()
    } else {
        rest.to_vec()
    };
    if !matches!(compact.len(), 2 | 4 | 6) {
        return None;
    }
    let hours = digits(&compact[..2])?;
    let minutes = if compact.len() >= 4 {
        digits(&compact[2..4])?
    } else {
        0
    };
    let seconds = if compact.len() == 6 {
        digits(&compact[4..6])?
    } else {
        0
    };
    if hours >= 24 || minutes >= 60 || seconds >= 60 {
        return None;
    }
    Some(sign * (i64::from(hours) * 3600 + i64::from(minutes) * 60 + i64::from(seconds)))
}

/// `parse_time` for a string: `str(value).replace("Z", "+00:00")` then
/// `datetime.fromisoformat`, restricted to timezone-aware extended-format
/// timestamps: `YYYY-MM-DD`, `T` or a space, `HH:MM[:SS[.f]]`, and an offset
/// (`Z`, `+HH`, `+HH:MM`, `+HHMM`, `+HH:MM:SS`). Naive and unreadable text is
/// `None`.
fn parse_iso(text: &str) -> Option<Instant> {
    let text = text.replace('Z', "+00:00");
    let bytes = text.as_bytes();
    if !text.is_ascii() || bytes.len() < 16 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b' ') {
        return None;
    }
    let year = i32::try_from(digits(&bytes[0..4])?).ok()?;
    let month = u8::try_from(digits(&bytes[5..7])?).ok()?;
    let day = u8::try_from(digits(&bytes[8..10])?).ok()?;
    if year < 1 {
        return None;
    }
    let date = Date::from_calendar_date(year, Month::try_from(month).ok()?, day).ok()?;
    if bytes[13] != b':' {
        return None;
    }
    let hour = digits(&bytes[11..13])?;
    let minute = digits(&bytes[14..16])?;
    let mut at = 16;
    let mut second = 0;
    let mut micros = 0_i128;
    if bytes.get(at) == Some(&b':') {
        second = digits(bytes.get(at + 1..at + 3)?)?;
        at += 3;
        if matches!(bytes.get(at), Some(b'.' | b',')) {
            let start = at + 1;
            let mut end = start;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end == start {
                return None;
            }
            let mut fraction: String = text[start..end].chars().take(6).collect();
            while fraction.len() < 6 {
                fraction.push('0');
            }
            micros = i128::from(fraction.parse::<u32>().ok()?);
            at = end;
        }
    }
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let offset = parse_offset(&bytes[at..])?;
    let local_seconds = i128::from(date.to_julian_day()) * 86_400
        + i128::from(hour) * 3600
        + i128::from(minute) * 60
        + i128::from(second);
    Some(Instant {
        micros: (local_seconds - i128::from(offset)) * MICROS_PER_SECOND + micros,
        hour: u8::try_from(hour).ok()?,
    })
}

/// `parse_time(value)`: only strings can be timestamps.
fn parse_time(value: Option<&Value>) -> Option<Instant> {
    parse_iso(value?.as_str()?)
}

/// `off_peak(now, window)`.
fn off_peak(now: Instant, window: (i64, i64)) -> bool {
    let (start, end) = window;
    let hour = i64::from(now.hour);
    if start < end {
        start <= hour && hour < end
    } else {
        hour >= start || hour < end
    }
}

/// `qoder_runs(runs, agents)`: rows of the given agents, newest `created_at`
/// first (stable for equal timestamps).
fn qoder_runs<'a>(
    raw: &'a Value,
    agents: &BTreeSet<String>,
) -> Result<Vec<&'a Map<String, Value>>, OpsError> {
    let mut keyed = Vec::new();
    for run in rows(raw, "runs") {
        let ours = run
            .get("agent_id")
            .and_then(Value::as_str)
            .is_some_and(|agent| agents.contains(agent));
        if ours {
            keyed.push((py_str_or_empty(run.get("created_at"))?, run));
        }
    }
    keyed.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(keyed.into_iter().map(|(_, run)| run).collect())
}

/// Sort key `seq or 0`.
fn seq_key(value: Option<&Value>) -> Result<f64, OpsError> {
    match value {
        Some(value) if truthy(value) => match value {
            Value::Bool(_) => Ok(1.0),
            Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0)),
            _ => Err(invalid("message seq must be a number")),
        },
        _ => Ok(0.0),
    }
}

/// `re.search(r"QODER_RESULT\**\s*:\s*`?([a-z_]+)", text)`, returning the group.
fn find_result(text: &str) -> Option<&str> {
    const MARKER: &str = "QODER_RESULT";
    let mut from = 0;
    while let Some(found) = text[from..].find(MARKER) {
        let start = from + found;
        let mut rest = &text[start + MARKER.len()..];
        rest = rest.trim_start_matches('*');
        rest = rest.trim_start_matches(is_space);
        if let Some(after) = rest.strip_prefix(':') {
            let after = after.trim_start_matches(is_space);
            let after = after.strip_prefix('`').unwrap_or(after);
            let length = after
                .bytes()
                .take_while(|b| b.is_ascii_lowercase() || *b == b'_')
                .count();
            if length > 0 {
                return Some(&after[..length]);
            }
        }
        from = start + 1;
    }
    None
}

/// `qoder_result(messages)`: the newest text message's `QODER_RESULT`, or
/// `missing`.
fn qoder_result(raw: &Value) -> Result<String, OpsError> {
    let mut texts = Vec::new();
    for message in rows(raw, "messages") {
        if message.get("type").and_then(Value::as_str) == Some("text") {
            texts.push((seq_key(message.get("seq"))?, message));
        }
    }
    texts.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    for (_, message) in texts {
        let content = py_str_or_empty(message.get("content"))?;
        if let Some(found) = find_result(&content) {
            return Ok(found.to_owned());
        }
    }
    Ok("missing".to_owned())
}

/// `paid_pools_walled(state_text)`: fails closed to `false`.
fn paid_pools_walled(state_text: Option<&str>) -> bool {
    let Some(text) = state_text else {
        return false;
    };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let walls = match root.get("walls") {
        Some(walls) if truthy(walls) => walls,
        _ => return false,
    };
    let Some(walls) = walls.as_object() else {
        return false;
    };
    let walled = walls.get("opendesign").and_then(Value::as_str) == Some("walled");
    let go_not_ok = match walls.get("go") {
        Some(go) if truthy(go) => go.as_str() != Some("ok"),
        _ => false,
    };
    walled && go_not_ok
}

/// The lane config a plan reads.
struct Config {
    peak_agent_id: String,
    offpeak_agent_id: Option<String>,
    offpeak_utc: (i64, i64),
    cap_peak: i64,
    cap_offpeak: i64,
    cap_paid_walled: Option<i64>,
    timeout_micros: i128,
}

fn field<'a>(object: &'a Map<String, Value>, name: &str) -> Result<&'a Value, OpsError> {
    object
        .get(name)
        .ok_or_else(|| invalid(format!("missing field `{name}`")))
}

fn string_field(object: &Map<String, Value>, name: &str) -> Result<String, OpsError> {
    field(object, name)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("`{name}` must be a string")))
}

fn int_field(object: &Map<String, Value>, name: &str) -> Result<i64, OpsError> {
    field(object, name)?
        .as_i64()
        .ok_or_else(|| invalid(format!("`{name}` must be an integer")))
}

fn object_field<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    field(object, name)?
        .as_object()
        .ok_or_else(|| invalid(format!("`{name}` must be an object")))
}

fn parse_config(value: &Value) -> Result<Config, OpsError> {
    let config = value
        .as_object()
        .ok_or_else(|| invalid("`config` must be an object"))?;
    string_field(config, "workflow_id")?;
    let window = field(config, "offpeak_utc")?
        .as_array()
        .filter(|items| items.len() == 2)
        .and_then(|items| Some((items[0].as_i64()?, items[1].as_i64()?)))
        .ok_or_else(|| invalid("`offpeak_utc` must be two integers"))?;
    let offpeak_agent_id = match config.get("offpeak_agent_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err(invalid("`offpeak_agent_id` must be a string or null")),
    };
    let cap_paid_walled = match config.get("cap_paid_walled") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => {
            if let Some(int) = number.as_i64() {
                Some(int)
            } else {
                let float = number
                    .as_f64()
                    .filter(|f| f.is_finite() && f.abs() < 9e15)
                    .ok_or_else(|| invalid("`cap_paid_walled` is out of range"))?;
                // `int(float)` truncates toward zero.
                Some(float.trunc() as i64)
            }
        }
        Some(_) => return Err(invalid("`cap_paid_walled` must be a number or null")),
    };
    let minutes = field(config, "child_timeout_minutes")?
        .as_f64()
        .filter(|m| m.is_finite() && m.abs() < 1e12)
        .ok_or_else(|| invalid("`child_timeout_minutes` must be a number"))?;
    Ok(Config {
        peak_agent_id: string_field(config, "peak_agent_id")?,
        offpeak_agent_id,
        offpeak_utc: window,
        cap_peak: int_field(config, "cap_peak")?,
        cap_offpeak: int_field(config, "cap_offpeak")?,
        cap_paid_walled,
        timeout_micros: (minutes * 60.0 * 1_000_000.0).round() as i128,
    })
}

fn parse_now(value: &Value) -> Result<Instant, OpsError> {
    value
        .as_str()
        .and_then(parse_iso)
        .ok_or_else(|| invalid("`now` must be an ISO-8601 timestamp with a UTC offset"))
}

/// Everything `plan` reads besides the config.
struct PlanInput<'a> {
    now: Instant,
    paid_walled: bool,
    workflow_response: &'a Value,
    todo_response: &'a Value,
    assignee_responses: &'a Map<String, Value>,
    runs_by_source: &'a Map<String, Value>,
    messages_by_run: &'a Map<String, Value>,
}

fn is_member(value: Option<&Value>, set: &BTreeSet<String>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| set.contains(text))
}

fn metadata_of(source: &Map<String, Value>) -> Option<&Map<String, Value>> {
    source.get("metadata").and_then(Value::as_object)
}

fn plan(config: &Config, input: &PlanInput) -> Result<Value, OpsError> {
    let workflow = unwrap(input.workflow_response, "workflow");
    let cheap = off_peak(input.now, config.offpeak_utc);
    let cheap_agent = config
        .offpeak_agent_id
        .as_deref()
        .filter(|id| !id.is_empty());
    let agent = match cheap_agent {
        Some(id) if cheap => id,
        _ => config.peak_agent_id.as_str(),
    };
    let qoder_agents: BTreeSet<String> = [Some(config.peak_agent_id.as_str()), cheap_agent]
        .into_iter()
        .flatten()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    let mut cap = if cheap {
        config.cap_offpeak
    } else {
        config.cap_peak
    };
    if input.paid_walled {
        cap = cap.max(
            config
                .cap_paid_walled
                .filter(|walled| *walled != 0)
                .unwrap_or(cap),
        );
    }

    let projects: Vec<&Value> = match workflow.and_then(|workflow| workflow.get("project_ids")) {
        None => Vec::new(),
        Some(value) if !truthy(value) => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(_) => return Err(invalid("`project_ids` must be a list")),
    };
    let in_projects = |source: &Map<String, Value>| {
        let id = source.get("project_id").unwrap_or(&Value::Null);
        projects.contains(&id)
    };

    let mut candidates: Vec<&Map<String, Value>> = rows(input.todo_response, "issues")
        .into_iter()
        .filter(|source| in_projects(source))
        .collect();
    for qoder_agent in &qoder_agents {
        let response = input
            .assignee_responses
            .get(qoder_agent)
            .unwrap_or(&Value::Null);
        for source in rows(response, "issues") {
            let settled = source
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| SETTLED.contains(&status));
            let handed_over = metadata_of(source)
                .and_then(|metadata| metadata.get("qoder_outcome"))
                .is_some_and(truthy);
            if in_projects(source) && !settled && !handed_over {
                candidates.push(source);
            }
        }
    }

    // `{s["id"]: s ...}.values()`: first position wins, the last data wins.
    let mut sources: Vec<&Map<String, Value>> = Vec::new();
    let mut position: HashMap<&str, usize> = HashMap::new();
    for source in candidates {
        let id = source
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("every source needs a string `id`"))?;
        match position.get(id) {
            Some(index) => sources[*index] = source,
            None => {
                position.insert(id, sources.len());
                sources.push(source);
            }
        }
    }
    let mut busy = i64::try_from(
        sources
            .iter()
            .filter(|source| is_member(source.get("assignee_id"), &qoder_agents))
            .count(),
    )
    .unwrap_or(i64::MAX);

    let mut actions = Vec::new();
    for source in sources {
        let identifier = source
            .get("identifier")
            .ok_or_else(|| invalid("every source needs an `identifier`"))?;
        let source_id = source.get("id").cloned().unwrap_or(Value::Null);
        let base = |action: &str| {
            let mut entry = Map::new();
            entry.insert("source".to_owned(), identifier.clone());
            entry.insert("source_id".to_owned(), source_id.clone());
            entry.insert("action".to_owned(), json!(action));
            entry
        };
        let status_is_todo = source.get("status").and_then(Value::as_str) == Some("todo");
        let assignee = source.get("assignee_id");
        if truthy_opt(assignee) && !is_member(assignee, &qoder_agents) {
            if status_is_todo {
                actions.push(Value::Object(base("skip_assigned")));
            }
            continue;
        }
        if !truthy_opt(assignee) {
            if !status_is_todo {
                continue;
            }
            if busy >= cap {
                let mut entry = base("wait_capacity");
                entry.insert("busy".to_owned(), json!(busy));
                entry.insert("cap".to_owned(), json!(cap));
                actions.push(Value::Object(entry));
                continue;
            }
            let mut entry = base("dispatch");
            entry.insert("agent_id".to_owned(), json!(agent));
            entry.insert(
                "window".to_owned(),
                json!(if cheap { "off_peak" } else { "peak" }),
            );
            actions.push(Value::Object(entry));
            busy += 1;
            continue;
        }
        let id = source.get("id").and_then(Value::as_str).unwrap_or_default();
        let runs = match input.runs_by_source.get(id) {
            Some(raw) => qoder_runs(raw, &qoder_agents)?,
            None => Vec::new(),
        };
        let timed_out = |start: Option<Instant>| {
            start.is_some_and(|start| input.now.micros - start.micros > config.timeout_micros)
        };
        let entry = match runs.first() {
            Some(run)
                if run
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|s| ACTIVE.contains(&s)) =>
            {
                let started = if truthy_opt(run.get("started_at")) {
                    parse_time(run.get("started_at"))
                } else {
                    parse_time(run.get("created_at"))
                };
                if timed_out(started) {
                    let mut entry = base("fallback");
                    entry.insert("reason".to_owned(), json!("qoder_timeout"));
                    entry.insert("cancel_run".to_owned(), run_id(run)?);
                    entry
                } else {
                    base("wait_qoder")
                }
            }
            Some(run) if run.get("status").and_then(Value::as_str) == Some("completed") => {
                let run_id = run_id(run)?;
                let messages = run_id
                    .as_str()
                    .and_then(|key| input.messages_by_run.get(key))
                    .unwrap_or(&Value::Null);
                let mut entry = base("return");
                entry.insert("result".to_owned(), json!(qoder_result(messages)?));
                entry.insert("run_id".to_owned(), run_id);
                entry
            }
            Some(run)
                if run
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|s| FAILED.contains(&s)) =>
            {
                let status = py_str(run.get("status").unwrap_or(&Value::Null))?;
                let error: String = py_str_or_empty(run.get("error"))?
                    .chars()
                    .take(300)
                    .collect();
                let mut entry = base("fallback");
                entry.insert("reason".to_owned(), json!(format!("qoder_run_{status}")));
                entry.insert("error".to_owned(), json!(error));
                entry.insert("run_id".to_owned(), run_id(run)?);
                entry
            }
            _ => {
                let dispatched = metadata_of(source)
                    .and_then(|metadata| parse_time(metadata.get("qoder_dispatched_at")));
                let assigned = dispatched.or_else(|| parse_time(source.get("updated_at")));
                if timed_out(assigned) {
                    let mut entry = base("fallback");
                    entry.insert("reason".to_owned(), json!("qoder_never_started"));
                    entry
                } else {
                    base("wait_qoder")
                }
            }
        };
        actions.push(Value::Object(entry));
    }
    Ok(json!({
        "window": if cheap { "off_peak" } else { "peak" },
        "agent_id": agent,
        "cap": cap,
        "busy": busy,
        "paid_walled": input.paid_walled,
        "actions": actions,
    }))
}

fn run_id(run: &Map<String, Value>) -> Result<Value, OpsError> {
    run.get("id")
        .cloned()
        .ok_or_else(|| invalid("every run used in an action needs an `id`"))
}

/// Handle one stdio request: `plan`, `off_peak`, `qoder_runs`, `qoder_result`
/// or `paid_pools_walled`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request.as_object().ok_or_else(|| invalid(MALFORMED))?;
    let op = field(object, "op")?
        .as_str()
        .ok_or_else(|| invalid("`op` must be a string"))?;
    match op {
        "plan" => {
            let config = parse_config(field(object, "config")?)?;
            let paid_walled = field(object, "paid_walled")?
                .as_bool()
                .ok_or_else(|| invalid("`paid_walled` must be a boolean"))?;
            let input = PlanInput {
                now: parse_now(field(object, "now")?)?,
                paid_walled,
                workflow_response: field(object, "workflow_response")?,
                todo_response: field(object, "todo_response")?,
                assignee_responses: object_field(object, "assignee_responses")?,
                runs_by_source: object_field(object, "runs_by_source")?,
                messages_by_run: object_field(object, "messages_by_run")?,
            };
            plan(&config, &input)
        }
        "off_peak" => {
            let now = parse_now(field(object, "now")?)?;
            let window = field(object, "window")?
                .as_array()
                .filter(|items| items.len() == 2)
                .and_then(|items| Some((items[0].as_i64()?, items[1].as_i64()?)))
                .ok_or_else(|| invalid("`window` must be two integers"))?;
            Ok(json!(off_peak(now, window)))
        }
        "qoder_runs" => {
            let agents = field(object, "agents")?
                .as_array()
                .ok_or_else(|| invalid("`agents` must be a list"))?
                .iter()
                .map(|agent| {
                    agent
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid("`agents` must hold strings"))
                })
                .collect::<Result<BTreeSet<_>, _>>()?;
            let runs = qoder_runs(field(object, "runs_response")?, &agents)?;
            Ok(Value::Array(
                runs.into_iter()
                    .map(|run| Value::Object(run.clone()))
                    .collect(),
            ))
        }
        "qoder_result" => Ok(json!(qoder_result(field(object, "messages_response")?)?)),
        "paid_pools_walled" => {
            let state = match field(object, "state_text")? {
                Value::Null => None,
                Value::String(text) => Some(text.as_str()),
                _ => return Err(invalid("`state_text` must be a string or null")),
            };
            Ok(json!(paid_pools_walled(state)))
        }
        _ => Err(invalid(format!("unknown op `{op}`"))),
    }
}
