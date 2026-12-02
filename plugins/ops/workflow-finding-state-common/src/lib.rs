//! Stable identity and recurrence-state helpers for workflow-health findings.
//!
//! The event fold accepts JSONL lines already supplied by its caller. This
//! crate does not read event files or access Multica, Git, or the network.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use agentmesh_ops_kit::OpsError;

const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_DAY: i128 = 86_400 * MICROS_PER_SECOND;
const SECONDS_PER_DAY: i64 = 86_400;

/// An instant on the timeline Python's `datetime` uses, stored as
/// microseconds since the Unix epoch. Ordering follows the instant, so an
/// event timestamp and a `since` bound compare like aware datetimes.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct EventTime {
    micros: i128,
}

impl EventTime {
    /// Microseconds since 1970-01-01T00:00:00Z.
    #[must_use]
    pub fn micros(self) -> i128 {
        self.micros
    }
}

/// Parse an ISO event timestamp and convert it to UTC, matching the Python
/// helper's `datetime.fromisoformat(...).astimezone(timezone.utc)` behavior.
///
/// The accepted spellings are the ones `datetime.fromisoformat` accepts: the
/// extended and basic date forms, any single separator character, optional
/// minutes and seconds, a `,` or `.` fraction truncated to microseconds, and
/// `Z`, `+HH`, `+HHMM`, `+HH:MM` or second-qualified offsets. A value without
/// an offset is read in the process local time zone, as Python's
/// `astimezone()` does; where the platform cannot report that offset the value
/// is read as UTC.
pub fn parse_event_dt(value: Option<&str>) -> Option<EventTime> {
    let value = value.filter(|value| !value.is_empty())?;
    let text = value.replace('Z', "+00:00");
    let (local_micros, offset_micros) = parse_iso_datetime(&text)?;
    let offset_micros = offset_micros.unwrap_or_else(local_offset_micros);
    Some(EventTime {
        micros: local_micros - offset_micros,
    })
}

/// The process time zone offset, as Python reads a naive timestamp.
/// `time` can only answer this soundly on some platforms; elsewhere the value
/// is read as UTC.
fn local_offset_micros() -> i128 {
    time::UtcOffset::current_local_offset().map_or(0, |offset| {
        i128::from(offset.whole_seconds()) * MICROS_PER_SECOND
    })
}

/// Local microseconds for the wall-clock text and, when it carries one, its
/// offset in microseconds.
fn parse_iso_datetime(text: &str) -> Option<(i128, Option<i128>)> {
    let (year, rest) = take_digits(text, 4)?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let (month, rest) = take_digits(rest, 2)?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let (day, rest) = take_digits(rest, 2)?;
    if year < 1 || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let (seconds_of_day, micros, offset_micros) = if rest.is_empty() {
        (0, 0, None)
    } else {
        let mut chars = rest.chars();
        // Python accepts any single non-digit character between date and time.
        if chars.next()?.is_ascii_digit() {
            return None;
        }
        let time_text = chars.as_str();
        let (time_text, offset_text) = match time_text.find(['+', '-']) {
            Some(index) => (&time_text[..index], Some(&time_text[index..])),
            None => (time_text, None),
        };
        let (seconds_of_day, micros) = parse_time_of_day(time_text)?;
        let offset_micros = match offset_text {
            Some(offset_text) => Some(parse_offset(offset_text)?),
            None => None,
        };
        (seconds_of_day, micros, offset_micros)
    };
    let days = days_from_civil(year, month, day);
    let local_micros = i128::from(days) * MICROS_PER_DAY
        + i128::from(seconds_of_day) * MICROS_PER_SECOND
        + i128::from(micros);
    Some((local_micros, offset_micros))
}

/// Seconds after local midnight and microseconds after the second.
fn parse_time_of_day(text: &str) -> Option<(i64, i64)> {
    let (hour, rest) = take_digits(text, 2)?;
    let mut minute = 0_i64;
    let mut second = 0_i64;
    let mut micros = 0_i64;
    let mut remaining = rest;
    if let Some((value, after)) = take_component(remaining) {
        minute = value;
        remaining = after;
        if let Some((value, after)) = take_component(remaining) {
            second = value;
            remaining = after;
            micros = take_fraction(remaining)?;
            remaining = strip_fraction(remaining);
        }
    }
    if !remaining.is_empty() {
        return None;
    }
    // Python reads exactly `24:00:00` as the next midnight.
    let midnight_24 = hour == 24 && minute == 0 && second == 0 && micros == 0;
    if hour > 24 || (hour == 24 && !midnight_24) || minute > 59 || second > 59 {
        return None;
    }
    let seconds_of_day = if midnight_24 {
        SECONDS_PER_DAY
    } else {
        hour * 3600 + minute * 60 + second
    };
    Some((seconds_of_day, micros))
}

/// The next `MM`/`SS` component. A leading `:` is optional on every component,
/// as Python's parser consumes it when present.
fn take_component(text: &str) -> Option<(i64, &str)> {
    let text = text.strip_prefix(':').unwrap_or(text);
    let (value, rest) = take_digits(text, 2)?;
    Some((value, rest))
}

/// Microseconds named by an optional `,`/`.` fraction, padded or truncated to
/// six digits. `None` only when a fraction marker has no digits.
fn take_fraction(text: &str) -> Option<i64> {
    if !(text.starts_with(',') || text.starts_with('.')) {
        return Some(0);
    }
    let after = &text[1..];
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let mut padded: String = after[..digits].chars().take(6).collect();
    while padded.len() < 6 {
        padded.push('0');
    }
    padded.parse().ok()
}

fn strip_fraction(text: &str) -> &str {
    if !(text.starts_with(',') || text.starts_with('.')) {
        return text;
    }
    let after = &text[1..];
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    &after[digits..]
}

/// `[+-]HH[:[MM[:[SS[.ffffff]]]]]` after the time, in microseconds. Python
/// validates only that the whole offset stays inside one day.
fn parse_offset(text: &str) -> Option<i128> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1_i128,
        b'-' => -1_i128,
        _ => return None,
    };
    let (hours, rest) = take_digits(&text[1..], 2)?;
    let mut remaining = rest;
    let mut minutes = 0_i64;
    let mut seconds = 0_i64;
    let mut micros = 0_i64;
    if let Some((value, after)) = take_component(remaining) {
        minutes = value;
        remaining = after;
        if let Some((value, after)) = take_component(remaining) {
            seconds = value;
            micros = take_fraction(after)?;
            remaining = strip_fraction(after);
        }
    }
    if !remaining.is_empty() {
        return None;
    }
    let total = i128::from(hours) * 3600 * MICROS_PER_SECOND
        + i128::from(minutes) * 60 * MICROS_PER_SECOND
        + i128::from(seconds) * MICROS_PER_SECOND
        + i128::from(micros);
    if total >= MICROS_PER_DAY {
        return None;
    }
    Some(total * sign)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Proleptic Gregorian date for days since 1970-01-01.
fn civil_from_days(days: i128) -> (i128, i128, i128) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i128::from(month <= 2);
    (year, month, day)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(year) => 29,
        _ => 28,
    }
}

/// Exactly `len` ASCII digits at the start of `text`.
fn take_digits(text: &str, len: usize) -> Option<(i64, &str)> {
    let head = text.get(..len)?;
    if !head.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((head.parse().ok()?, &text[len..]))
}

/// Return the SHA-256 identity for the Python-stable `code` and `path` fields.
/// Evidence, severity, and every other finding property are deliberately
/// ignored.
pub fn finding_fingerprint(finding: &Value) -> String {
    let mut stable = Map::new();
    stable.insert(
        "code".to_owned(),
        finding.get("code").cloned().unwrap_or(Value::Null),
    );
    stable.insert(
        "path".to_owned(),
        finding.get("path").cloned().unwrap_or(Value::Null),
    );
    let serialized = python_json(&Value::Object(stable));
    let digest = Sha256::digest(serialized.as_bytes());
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn python_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => {
            serde_json::to_string(value).expect("serializing a string cannot fail")
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(python_json)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    python_json(&Value::String(key.clone())),
                    python_json(value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python `datetime.isoformat()` of the UTC instant.
fn python_isoformat(value: EventTime) -> String {
    let days = value.micros.div_euclid(MICROS_PER_DAY);
    let in_day = value.micros.rem_euclid(MICROS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let seconds = in_day / MICROS_PER_SECOND;
    let micros = in_day % MICROS_PER_SECOND;
    let mut formatted = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    );
    if micros != 0 {
        formatted.push_str(&format!(".{micros:06}"));
    }
    formatted.push_str("+00:00");
    formatted
}

/// Classify the current state from a prior finding record.
pub fn current_finding_state(previous: Option<&Value>) -> &'static str {
    let Some(previous) = previous.filter(|value| is_truthy(value)) else {
        return "new";
    };
    let prior_state = previous
        .get("finding_state")
        .filter(|value| is_truthy(value))
        .and_then(Value::as_str)
        .unwrap_or("");
    if prior_state == "acknowledged" {
        "acknowledged"
    } else if prior_state == "resolved" {
        "new"
    } else {
        "unchanged"
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// Fold caller-supplied synthetic JSONL records into the latest state for each
/// fingerprint. The caller supplies records in the same order that sorted
/// Python event files and their lines would be read.
pub fn prior_finding_state(since: EventTime, event_lines: &[String]) -> BTreeMap<String, Value> {
    let mut state = BTreeMap::new();
    for line in event_lines {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event.get("controller").and_then(Value::as_str) != Some("workflow-health-audit") {
            continue;
        }

        let timestamp = event.get("ts").and_then(Value::as_str);
        if parse_event_dt(timestamp).is_some_and(|timestamp| timestamp < since) {
            continue;
        }
        let Some(items) = event.get("finding_fingerprints").and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let Some(fingerprint) = item.get("fingerprint") else {
                continue;
            };
            if !is_truthy(fingerprint) {
                continue;
            }
            state.insert(python_str(fingerprint), item.clone());
        }
    }
    state
}

fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(python_repr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    python_repr(&Value::String(key.clone())),
                    python_repr(value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn python_repr(value: &Value) -> String {
    match value {
        Value::String(value) => {
            let quote = if value.contains('\'') && !value.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut result = String::with_capacity(value.len() + 2);
            result.push(quote);
            for ch in value.chars() {
                match ch {
                    '\\' => result.push_str("\\\\"),
                    '\n' => result.push_str("\\n"),
                    '\r' => result.push_str("\\r"),
                    '\t' => result.push_str("\\t"),
                    ch if ch == quote => {
                        result.push('\\');
                        result.push(ch);
                    }
                    ch => result.push(ch),
                }
            }
            result.push(quote);
            result
        }
        _ => python_str(value),
    }
}

/// Handle one stdio JSON request.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("operation must be a string"))?;
    match operation {
        "parse_event_dt" => {
            let value = request.get("value").and_then(Value::as_str);
            let parsed = parse_event_dt(value).map(python_isoformat);
            Ok(json!({ "value": parsed }))
        }
        "finding_fingerprint" => {
            let finding = request
                .get("finding")
                .filter(|value| value.is_object())
                .ok_or_else(|| OpsError::invalid_request("finding must be an object"))?;
            Ok(json!(finding_fingerprint(finding)))
        }
        "current_finding_state" => {
            let previous = request.get("previous");
            Ok(json!(current_finding_state(previous)))
        }
        "prior_finding_state" => {
            let since_text = request
                .get("since")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("since must be an ISO timestamp"))?;
            let since = parse_event_dt(Some(since_text))
                .ok_or_else(|| OpsError::invalid_request("since must be a valid ISO timestamp"))?;
            let lines = request
                .get("event_lines")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    OpsError::invalid_request("event_lines must be an array of strings")
                })?;
            let lines = lines
                .iter()
                .map(|line| {
                    line.as_str().map(str::to_owned).ok_or_else(|| {
                        OpsError::invalid_request("event_lines must contain only strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let state = prior_finding_state(since, &lines)
                .into_iter()
                .collect::<Map<String, Value>>();
            Ok(Value::Object(state))
        }
        _ => Err(OpsError::invalid_request("unknown operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_event_dt_normalizes_offsets_and_rejects_malformed_values() {
        assert_eq!(
            python_isoformat(
                parse_event_dt(Some("2026-08-02T12:00:00+09:00")).expect("valid timestamp")
            ),
            "2026-08-02T03:00:00+00:00"
        );
        assert_eq!(
            python_isoformat(
                parse_event_dt(Some("2026-08-02T12:00:00.123456789+09:00"))
                    .expect("fractional timestamp")
            ),
            "2026-08-02T03:00:00.123456+00:00"
        );
        assert!(parse_event_dt(Some("not-a-date")).is_none());
        assert!(parse_event_dt(None).is_none());
    }

    #[test]
    fn parse_event_dt_accepts_python_spellings_and_rejects_invalid_dates() {
        for (text, expected) in [
            ("20260802T120000+0900", "2026-08-02T03:00:00+00:00"),
            ("20260802T1200+0900", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T12:00:00+09", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02 12:00:00+09:00", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T24:00:00+09:00", "2026-08-02T15:00:00+00:00"),
            ("2026-08-02T12:00:00+09:00:30", "2026-08-02T02:59:30+00:00"),
            (
                "2026-08-02T12:00:00,5+09:00",
                "2026-08-02T03:00:00.500000+00:00",
            ),
        ] {
            assert_eq!(
                python_isoformat(parse_event_dt(Some(text)).expect(text)),
                expected,
                "{text}"
            );
        }
        for text in [
            "2026-08-02T25:00:00+09:00",
            "2026-13-02T12:00:00+09:00",
            "2026-02-30T12:00:00+09:00",
            "2026-08-02T12:00:00+24:00",
        ] {
            assert!(parse_event_dt(Some(text)).is_none(), "{text}");
        }
        // Python reads an offset-free value in the process time zone.
        assert!(parse_event_dt(Some("2026-08-02T12:00:00")).is_some());
    }

    #[test]
    fn fingerprint_uses_python_json_spacing_and_stable_fields_only() {
        let first = json!({"code":"audit_error", "path":"src/é.rs", "severity":"warning"});
        let second = json!({"path":"src/é.rs", "code":"audit_error", "detail":{"count":99}});
        assert_eq!(finding_fingerprint(&first), finding_fingerprint(&second));
    }
}
