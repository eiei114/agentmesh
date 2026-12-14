//! Deterministic, read-only port of the direct tick health assessment.
//!
//! Ports `parse_stamp`, `in_flight`, `assess` and `findings` from
//! `direct-tick-status.py`. The ledger reader, the Task Scheduler query, the
//! controller schedule table and `collect` stay outside this crate: the caller
//! supplies the controller spec, already loaded ordered ledger rows, an
//! optional scheduler snapshot and an explicit clock. Nothing here reads a
//! file, the system clock, the scheduler or the network.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use agentmesh_ops_kit::OpsError;

/// Verdicts that need a person. Mirrors Python's `ATTENTION`.
pub const ATTENTION: &[&str] = &["failing", "stale", "missing"];

/// JST is a fixed UTC+9 offset, like Python's `timezone(timedelta(hours=9))`.
pub const JST_OFFSET_SECONDS: i32 = 9 * 3600;

const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_HOUR: i64 = 3600 * MICROS_PER_SECOND;
const MICROS_PER_DAY: i64 = 24 * MICROS_PER_HOUR;
const JST_OFFSET_MICROS: i64 = JST_OFFSET_SECONDS as i64 * MICROS_PER_SECOND;

fn next_action(verdict: &str) -> &'static str {
    match verdict {
        "failing" => "Read last_failure and fix that step; the tick retries every interval but repeats the same error.",
        "stale" => "Task Scheduler is not firing (or an in-flight tick outlived its ExecutionTimeLimit): check the task state, the PC session and `register-direct-controller-tasks.ps1`.",
        _ => "Register it with `register-direct-controller-tasks.ps1`, or resume its paused Autopilot (never both).",
    }
}

// ---------------------------------------------------------------------------
// Timestamps

/// A parsed instant. `offset` is `None` for a naive (offset-less) timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    /// Microseconds since the Unix epoch, as if a naive stamp were UTC.
    micros: i64,
    offset: Option<i32>,
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

fn digits(text: &[u8]) -> Option<i64> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.iter()
        .try_fold(0_i64, |acc, d| Some(acc * 10 + i64::from(d - b'0')))
}

/// Parse the extended ISO 8601 forms Python's `datetime.fromisoformat` accepts
/// for ledger and scheduler stamps: `YYYY-MM-DD`, an optional `T`/space time
/// `HH[:MM[:SS[.f+]]]` (extra fraction digits are truncated to microseconds,
/// as Python does, and `24:00:00` rolls to the next day), and an optional
/// `Z`, `±HH`, `±HHMM`, `±HH:MM` or `±HH:MM:SS` offset. Basic-format dates and
/// week dates are outside the contract and read as unparseable.
fn parse_iso(text: &str) -> Option<Stamp> {
    let normalized = text.replace('Z', "+00:00");
    let bytes = normalized.as_bytes();
    if !normalized.is_ascii() || bytes.len() < 10 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = digits(&bytes[0..4])?;
    let month = digits(&bytes[5..7])?;
    let day = digits(&bytes[8..10])?;
    if year < 1 || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let (mut hour, mut minute, mut second, mut micro) = (0, 0, 0, 0);
    let mut offset = None;
    if bytes.len() > 10 {
        if !matches!(bytes[10], b'T' | b't' | b' ') {
            return None;
        }
        let rest = &bytes[11..];
        let split = rest.iter().position(|b| matches!(b, b'+' | b'-'));
        let (time, zone) = match split {
            Some(at) => (&rest[..at], Some(&rest[at..])),
            None => (rest, None),
        };
        // Time: HH[:MM[:SS[.f+]]]
        if time.len() < 2 {
            return None;
        }
        hour = digits(&time[0..2])?;
        let mut tail = &time[2..];
        if let Some(stripped) = tail.strip_prefix(b":") {
            if stripped.len() < 2 {
                return None;
            }
            minute = digits(&stripped[0..2])?;
            tail = &stripped[2..];
            if let Some(stripped) = tail.strip_prefix(b":") {
                if stripped.len() < 2 {
                    return None;
                }
                second = digits(&stripped[0..2])?;
                tail = &stripped[2..];
                if let Some(stripped) = tail.strip_prefix(b".").or_else(|| tail.strip_prefix(b","))
                {
                    if stripped.is_empty() || !stripped.iter().all(u8::is_ascii_digit) {
                        return None;
                    }
                    let mut value = 0_i64;
                    for index in 0..6 {
                        value = value * 10 + stripped.get(index).map_or(0, |d| i64::from(d - b'0'));
                    }
                    micro = value;
                    tail = &[];
                }
            }
        }
        if !tail.is_empty() {
            return None;
        }
        if let Some(zone) = zone {
            offset = Some(parse_offset(zone)?);
        }
    }
    if minute > 59 || second > 59 {
        return None;
    }
    let mut days = days_from_civil(year, month, day);
    if hour == 24 {
        if minute != 0 || second != 0 || micro != 0 {
            return None;
        }
        hour = 0;
        days += 1;
    } else if hour > 23 {
        return None;
    }
    let local = days * MICROS_PER_DAY
        + hour * MICROS_PER_HOUR
        + minute * 60 * MICROS_PER_SECOND
        + second * MICROS_PER_SECOND
        + micro;
    let micros = local - i64::from(offset.unwrap_or(0)) * MICROS_PER_SECOND;
    Some(Stamp { micros, offset })
}

fn parse_offset(zone: &[u8]) -> Option<i32> {
    let sign: i64 = if zone.first() == Some(&b'-') { -1 } else { 1 };
    let body = &zone[1..];
    let (h, m, s) = match body.len() {
        2 => (digits(body)?, 0, 0),
        4 => (digits(&body[0..2])?, digits(&body[2..4])?, 0),
        5 if body[2] == b':' => (digits(&body[0..2])?, digits(&body[3..5])?, 0),
        8 if body[2] == b':' && body[5] == b':' => (
            digits(&body[0..2])?,
            digits(&body[3..5])?,
            digits(&body[6..8])?,
        ),
        _ => return None,
    };
    if m > 59 || s > 59 {
        return None;
    }
    let total = h * 3600 + m * 60 + s;
    if total >= 24 * 3600 {
        return None;
    }
    i32::try_from(sign * total).ok()
}

/// Python's `parse_stamp`: Task Scheduler strings carry seven fractional
/// digits; a stamp without an offset is read as JST; unknown input is `None`.
/// Only strings parse; Python also stringifies other JSON scalars first, which
/// never yields a valid timestamp for the values a scheduler snapshot holds.
fn parse_stamp(value: Option<&Value>) -> Option<Stamp> {
    let mut stamp = parse_iso(value?.as_str()?)?;
    if stamp.offset.is_none() {
        stamp.offset = Some(JST_OFFSET_SECONDS);
        stamp.micros -= JST_OFFSET_MICROS;
    }
    Some(stamp)
}

/// `datetime.isoformat()` for an aware stamp shown in `offset`, optionally with
/// `timespec="minutes"`.
fn isoformat(utc_micros: i64, offset: i32, minutes_only: bool) -> String {
    let local = utc_micros + i64::from(offset) * MICROS_PER_SECOND;
    let days = local.div_euclid(MICROS_PER_DAY);
    let rem = local.rem_euclid(MICROS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / MICROS_PER_HOUR;
    let minute = rem % MICROS_PER_HOUR / (60 * MICROS_PER_SECOND);
    let second = rem % (60 * MICROS_PER_SECOND) / MICROS_PER_SECOND;
    let micro = rem % MICROS_PER_SECOND;
    let mut out = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}");
    if !minutes_only {
        out.push_str(&format!(":{second:02}"));
        if micro != 0 {
            out.push_str(&format!(".{micro:06}"));
        }
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    out.push_str(&format!("{sign}{:02}:{:02}", abs / 3600, abs % 3600 / 60));
    if abs % 60 != 0 {
        out.push_str(&format!(":{:02}", abs % 60));
    }
    out
}

fn jst_minutes(utc_micros: i64) -> String {
    isoformat(utc_micros, JST_OFFSET_SECONDS, true)
}

fn jst_hour(utc_micros: i64) -> i64 {
    (utc_micros + JST_OFFSET_MICROS)
        .div_euclid(MICROS_PER_HOUR)
        .rem_euclid(24)
}

/// An aware instant from a required request field (`now`, a ledger row stamp).
fn aware_stamp(text: Option<&Value>, what: &str) -> Result<Stamp, OpsError> {
    let text = text.and_then(Value::as_str).ok_or_else(|| {
        OpsError::invalid_request(format!("{what} must be an ISO timestamp string"))
    })?;
    let stamp = parse_iso(text)
        .ok_or_else(|| OpsError::invalid_request(format!("{what} is not an ISO timestamp")))?;
    if stamp.offset.is_none() {
        return Err(OpsError::invalid_request(format!(
            "{what} must carry a UTC offset"
        )));
    }
    Ok(stamp)
}

// ---------------------------------------------------------------------------
// Python value helpers

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `str(value)` for the scalar JSON values a ledger row holds.
fn python_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(OpsError::invalid_request(
            "health, reason and state must be strings, integers, booleans or null",
        )),
    }
}

fn number(value: Option<&Value>, what: &str) -> Result<f64, OpsError> {
    match value {
        Some(Value::Number(n)) => n
            .as_f64()
            .ok_or_else(|| OpsError::invalid_request(format!("{what} is not a finite number"))),
        _ => Err(OpsError::invalid_request(format!(
            "{what} must be a number"
        ))),
    }
}

fn object<'a>(value: Option<&'a Value>, what: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("{what} must be an object")))
}

// ---------------------------------------------------------------------------
// Assessment

struct Spec<'a> {
    key: &'a Value,
    task: &'a Value,
    interval: f64,
    limit_value: &'a Value,
    limit: f64,
    hours: Vec<i64>,
}

fn spec_from(value: Option<&Value>) -> Result<Spec<'_>, OpsError> {
    let map = object(value, "spec")?;
    let missing = |name: &str| OpsError::invalid_request(format!("spec.{name} is required"));
    let hours = map
        .get("hours")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("spec.hours must be an array of integers"))?
        .iter()
        .map(|hour| {
            hour.as_i64()
                .ok_or_else(|| OpsError::invalid_request("spec.hours must be an array of integers"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Spec {
        key: map.get("key").ok_or_else(|| missing("key"))?,
        task: map.get("task").ok_or_else(|| missing("task"))?,
        interval: number(map.get("interval"), "spec.interval")?,
        limit_value: map.get("limit").ok_or_else(|| missing("limit"))?,
        limit: number(map.get("limit"), "spec.limit")?,
        hours,
    })
}

fn rows_from(value: Option<&Value>) -> Result<&[Value], OpsError> {
    match value {
        Some(Value::Array(rows)) => {
            if rows.iter().all(Value::is_object) {
                Ok(rows)
            } else {
                Err(OpsError::invalid_request(
                    "rows must be an array of objects",
                ))
            }
        }
        _ => Err(OpsError::invalid_request(
            "rows must be an array of objects",
        )),
    }
}

fn task_from(value: Option<&Value>) -> Result<Option<&Map<String, Value>>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(OpsError::invalid_request("task must be an object or null")),
    }
}

/// Instant of the newest ledger row. Python parses it for every assessment.
fn last_finished(rows: &[Value]) -> Result<Option<i64>, OpsError> {
    rows.last()
        .map(|row| aware_stamp(row.get("finished_at"), "rows[-1].finished_at").map(|s| s.micros))
        .transpose()
}

struct InFlight {
    started: i64,
    minutes: f64,
    over_limit: bool,
}

impl InFlight {
    fn to_json(&self) -> Value {
        json!({
            "started_at": jst_minutes(self.started),
            "minutes": round_one(self.minutes),
            "over_limit": self.over_limit,
        })
    }
}

/// Python `round(x, 1)`: correctly rounded to the exact binary value, ties to
/// even. Rust's fixed-precision formatting rounds the same way.
fn round_one(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

fn in_flight(
    spec: &Spec<'_>,
    last: Option<i64>,
    task: Option<&Map<String, Value>>,
    now: i64,
) -> Result<Option<InFlight>, OpsError> {
    let Some(task) = task else { return Ok(None) };
    let state = match task.get("state") {
        Some(value) if truthy(value) => python_str(value)?,
        _ => String::new(),
    };
    if state != "Running" {
        return Ok(None);
    }
    let Some(started) = parse_stamp(task.get("last_run")) else {
        return Ok(None);
    };
    if last.is_some_and(|last| started.micros <= last) {
        return Ok(None);
    }
    #[allow(clippy::cast_precision_loss)]
    let minutes = (now - started.micros) as f64 / 1e6 / 60.0;
    Ok(Some(InFlight {
        started: started.micros,
        minutes,
        over_limit: minutes > spec.limit,
    }))
}

/// Microseconds of `[start, end)` falling in JST hours the task is not
/// scheduled for.
fn quiet_micros(hours: &[i64], start: i64, end: i64) -> i64 {
    if end <= start {
        return 0;
    }
    let mut total = 0;
    let mut cursor = start;
    while cursor < end {
        let local = cursor + JST_OFFSET_MICROS;
        let boundary =
            (local.div_euclid(MICROS_PER_HOUR) + 1) * MICROS_PER_HOUR - JST_OFFSET_MICROS;
        let step_end = boundary.min(end);
        if !hours.contains(&jst_hour(cursor)) {
            total += step_end - cursor;
        }
        cursor = step_end;
    }
    total
}

#[allow(clippy::cast_possible_truncation)]
fn minutes_to_micros(minutes: f64) -> i64 {
    (minutes * 60.0 * 1e6).round_ties_even() as i64
}

fn assess(
    spec: &Spec<'_>,
    rows: &[Value],
    task: Option<&Map<String, Value>>,
    now: i64,
) -> Result<Value, OpsError> {
    let mut by_health: BTreeMap<String, i64> = BTreeMap::new();
    for row in rows {
        let health = match row.get("health") {
            Some(value) if truthy(value) => python_str(value)?,
            _ if row.get("ok") != Some(&Value::Bool(true)) => "failed".to_owned(),
            _ => "ok".to_owned(),
        };
        *by_health.entry(health).or_default() += 1;
    }
    let mut out = Map::new();
    out.insert("controller".into(), spec.key.clone());
    out.insert("task".into(), spec.task.clone());
    out.insert("ticks".into(), json!(rows.len()));
    out.insert("limit".into(), spec.limit_value.clone());
    out.insert("by_health".into(), json!(by_health));
    if let Some(task) = task {
        for (target, source) in [
            ("task_state", "state"),
            ("last_task_result", "last_result"),
            ("last_task_run", "last_run"),
            ("next_run", "next_run"),
        ] {
            out.insert(
                target.into(),
                task.get(source).cloned().unwrap_or(Value::Null),
            );
        }
    }
    let is_ok = |row: &Value| row.get("ok") == Some(&Value::Bool(true));
    let streak = rows.iter().rev().take_while(|row| !is_ok(row)).count();
    if let Some(failure) = rows.iter().rev().find(|row| !is_ok(row)) {
        let reason = match failure.get("reason") {
            Some(value) if truthy(value) => value,
            _ => failure.get("health").unwrap_or(&Value::Null),
        };
        let text: String = python_str(reason)?.chars().take(200).collect();
        out.insert(
            "last_failure".into(),
            json!({
                "at": failure.get("finished_at").cloned().unwrap_or(Value::Null),
                "reason": text,
            }),
        );
    }
    let last = last_finished(rows)?;
    out.insert(
        "last_tick".into(),
        last.map_or(Value::Null, |last| Value::String(jst_minutes(last))),
    );
    // Silence is measured over scheduled hours only (see `quiet_micros`).
    let late = last.is_none_or(|last| {
        now - last - quiet_micros(&spec.hours, last, now)
            > minutes_to_micros(2.0 * spec.interval + 5.0)
    });
    let live = in_flight(spec, last, task, now)?;
    if let Some(live) = &live {
        out.insert("in_flight".into(), live.to_json());
    }
    let in_hours = spec.hours.contains(&jst_hour(now));
    let verdict = if task.is_none() {
        "missing"
    } else if streak >= 3 {
        // Repeated finished failures stay actionable; a running retry does
        // not erase three real ones.
        "failing"
    } else if live.as_ref().is_some_and(|live| !live.over_limit) && in_hours {
        "running"
    } else if late && in_hours {
        "stale"
    } else if streak > 0 {
        "degraded"
    } else {
        "healthy"
    };
    out.insert("verdict".into(), json!(verdict));
    out.insert("consecutive_failures".into(), json!(streak));
    if spec.key.as_str() == Some("work-queue") {
        if let Some(row) = rows.last() {
            let recovery = match row.get("repair_recovery") {
                Some(value) if truthy(value) => value
                    .as_object()
                    .ok_or_else(|| OpsError::invalid_request("repair_recovery must be an object"))?
                    .clone(),
                _ => Map::new(),
            };
            if let Some(held) = recovery.get("held").filter(|held| truthy(held)) {
                out.insert("held_sources".into(), held.clone());
            }
        }
    }
    if spec.key.as_str() == Some("review-sentinel") {
        let wakeups = rows
            .iter()
            .filter(|row| row.get("health") == Some(&json!("review_triggered")))
            .count();
        out.insert("review_wakeups".into(), json!(wakeups));
    }
    Ok(Value::Object(out))
}

fn findings(summary: Option<&Value>) -> Result<Value, OpsError> {
    let controllers = object(summary, "summary")?
        .get("controllers")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("summary.controllers must be an array"))?;
    let mut out = Vec::new();
    for row in controllers {
        let row = object(Some(row), "summary.controllers[]")?;
        let verdict = row
            .get("verdict")
            .ok_or_else(|| OpsError::invalid_request("controller row has no verdict"))?;
        if matches!(verdict, Value::Array(_) | Value::Object(_)) {
            return Err(OpsError::invalid_request("verdict must be a scalar"));
        }
        let Some(verdict) = verdict.as_str().filter(|v| ATTENTION.contains(v)) else {
            continue;
        };
        let detail: Map<String, Value> = [
            "controller",
            "task",
            "last_tick",
            "consecutive_failures",
            "last_failure",
            "task_state",
            "last_task_result",
            "last_task_run",
            "in_flight",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), row.get(key).cloned().unwrap_or(Value::Null)))
        .collect();
        out.push(json!({
            "code": format!("direct_controller_tick_{verdict}"),
            "severity": "warning",
            "detail": detail,
            "count": 1,
            "next_action": next_action(verdict),
        }));
    }
    Ok(Value::Array(out))
}

/// Handle one stdio request.
///
/// `operation` is `assess` (default), `in_flight`, `parse_stamp` or
/// `findings`. `assess` and `in_flight` take `spec`, `rows`, optional `task`
/// and an offset-carrying `now`; `parse_stamp` takes `value`; `findings` takes
/// the `summary` an `assess` set produced.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let operation = match request.get("operation") {
        None => "assess",
        Some(Value::String(name)) => name.as_str(),
        Some(_) => return Err(OpsError::invalid_request("operation must be a string")),
    };
    match operation {
        "parse_stamp" => Ok(
            parse_stamp(request.get("value")).map_or(Value::Null, |stamp| {
                let offset = stamp.offset.unwrap_or(JST_OFFSET_SECONDS);
                Value::String(isoformat(stamp.micros, offset, false))
            }),
        ),
        "findings" => findings(request.get("summary")),
        "assess" | "in_flight" => {
            let spec = spec_from(request.get("spec"))?;
            let rows = rows_from(request.get("rows"))?;
            let task = task_from(request.get("task"))?;
            let now = aware_stamp(request.get("now"), "now")?.micros;
            if operation == "assess" {
                assess(&spec, rows, task, now)
            } else {
                let last = last_finished(rows)?;
                Ok(in_flight(&spec, last, task, now)?.map_or(Value::Null, |live| live.to_json()))
            }
        }
        other => Err(OpsError::invalid_request(format!(
            "unknown operation: {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Value {
        json!({"key": "work-queue", "task": "T", "interval": 10, "limit": 30, "hours": (1..24).collect::<Vec<_>>()})
    }

    fn assess_with(rows: Value, task: Value, now: &str) -> Result<Value, OpsError> {
        handle_request(json!({"spec": spec(), "rows": rows, "task": task, "now": now}))
    }

    #[test]
    fn seven_digit_and_offsetless_stamps_parse() {
        let seven = parse_iso("2026-12-12T10:00:00.1234567+09:00").unwrap();
        let plain = parse_iso("2026-12-12T10:00:00.123456+09:00").unwrap();
        assert_eq!(seven, plain);
        let naive = parse_stamp(Some(&json!("2026-12-12T10:00:00"))).unwrap();
        assert_eq!(naive.offset, Some(JST_OFFSET_SECONDS));
        assert!(parse_stamp(Some(&json!("garbage"))).is_none());
        assert!(parse_stamp(Some(&json!(5))).is_none());
        assert!(parse_stamp(None).is_none());
    }

    #[test]
    fn isoformat_round_trips() {
        let stamp = parse_iso("2026-12-12T10:00:30.5+05:30").unwrap();
        assert_eq!(
            isoformat(stamp.micros, 19800, false),
            "2026-12-12T10:00:30.500000+05:30"
        );
        assert_eq!(jst_minutes(stamp.micros), "2026-12-12T13:30+09:00");
    }

    #[test]
    fn rounding_matches_python_half_even() {
        assert!((round_one(0.25) - 0.2).abs() < f64::EPSILON);
        assert!((round_one(0.75) - 0.8).abs() < f64::EPSILON);
        assert!((round_one(12.0) - 12.0).abs() < f64::EPSILON);
    }

    #[test]
    fn missing_task_is_missing() {
        let out = assess_with(json!([]), Value::Null, "2026-12-12T03:00:00+00:00").unwrap();
        assert_eq!(out["verdict"], "missing");
        assert_eq!(out["last_tick"], Value::Null);
    }

    #[test]
    fn naive_ledger_or_clock_is_rejected() {
        let rows = json!([{"ok": true, "finished_at": "2026-12-12T10:00:00"}]);
        assert!(assess_with(rows, json!({"state": "Ready"}), "2026-12-12T03:00:00Z").is_err());
        assert!(assess_with(json!([]), Value::Null, "2026-12-12T03:00:00").is_err());
        assert!(handle_request(json!({"operation": "nope"})).is_err());
    }

    #[test]
    fn findings_skip_healthy_rows() {
        let summary = json!({"controllers": [
            {"controller": "a", "verdict": "healthy"},
            {"controller": "b", "verdict": "stale", "last_tick": "x"},
        ]});
        let out = handle_request(json!({"operation": "findings", "summary": summary})).unwrap();
        assert_eq!(out.as_array().unwrap().len(), 1);
        assert_eq!(out[0]["code"], "direct_controller_tick_stale");
        assert_eq!(out[0]["detail"]["last_tick"], "x");
        assert_eq!(out[0]["detail"]["task"], Value::Null);
    }
}
