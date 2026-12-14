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
/// This is a port of CPython's ISO parser and accepts exactly the spellings
/// `datetime.fromisoformat` accepts: extended and basic dates, ISO week dates,
/// any single character between date and time, `HH[:?MM[:?SS]]` with consistent
/// separators, a `,` or `.` fraction truncated to microseconds, and `Z`, `+HH`,
/// `+HHMM`, `+HH:MM` or second-qualified offsets. Repeated separators, mixed
/// separators, and out-of-range components are rejected as Python rejects them.
/// A value without an offset is read in the process local time zone, as
/// Python's `astimezone()` does; where the platform cannot report that offset
/// the value is read as UTC.
pub fn parse_event_dt(value: Option<&str>) -> Option<EventTime> {
    let value = value.filter(|value| !value.is_empty())?;
    let text = value.replace('Z', "+00:00");
    let (wall_micros, offset_micros) = parse_iso_datetime(&text)?;
    let offset_micros = offset_micros.unwrap_or_else(local_offset_micros);
    let micros = wall_micros - offset_micros;
    // `astimezone()` raises `OverflowError` outside the representable range.
    let earliest = i128::from(days_from_civil(1, 1, 1)) * MICROS_PER_DAY;
    let latest = i128::from(days_from_civil(9999, 12, 31)) * MICROS_PER_DAY + MICROS_PER_DAY - 1;
    (earliest..=latest)
        .contains(&micros)
        .then_some(EventTime { micros })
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
    // `_sanitize_isoformat_str` rejects anything shorter than seven characters.
    if text.chars().count() < 7 {
        return None;
    }
    let bytes = text.as_bytes();
    let end = bytes.len();
    let separator = separator_location(bytes, end)?;
    let (year, month, day) = parse_isoformat_date(bytes, separator)?;
    let (year, month, day, seconds_of_day, micros, offset_micros) = if end > separator {
        // Python skips exactly one character, whatever it is.
        let time_start = separator + utf8_char_width(bytes[separator]);
        let (hour, minute, second, micros, offset_micros) =
            parse_isoformat_time(bytes, time_start, end)?;
        let (year, month, day, seconds_of_day) = if hour == 24 {
            // Python rolls the read date forward only for a real month and a
            // day the month contains; every other `24:00` value reaches the
            // constructor as hour 24, which it rejects.
            if !(1..=12).contains(&month) {
                return None;
            }
            let last_day = days_in_month(year, month);
            if day > last_day {
                return None;
            }
            // Python reads exactly `24:00:00` as the next midnight.
            if minute != 0 || second != 0 || micros != 0 {
                return None;
            }
            let (year, month, day) = next_midnight(year, month, day, last_day);
            (year, month, day, 0)
        } else {
            if hour > 23 || minute > 59 || second > 59 {
                return None;
            }
            (year, month, day, hour * 3600 + minute * 60 + second)
        };
        (year, month, day, seconds_of_day, micros, offset_micros)
    } else {
        (year, month, day, 0, 0, None)
    };
    check_date_args(year, month, day)?;
    let wall_micros = i128::from(days_from_civil(year, month, day)) * MICROS_PER_DAY
        + i128::from(seconds_of_day) * MICROS_PER_SECOND
        + i128::from(micros);
    Some((wall_micros, offset_micros))
}

/// Bytes the character starting at `lead` occupies in UTF-8.
fn utf8_char_width(lead: u8) -> usize {
    if lead & 0x80 == 0 {
        1
    } else {
        match lead & 0xf0 {
            0xe0 => 3,
            0xf0 => 4,
            _ => 2,
        }
    }
}

/// `_find_isoformat_datetime_separator`: where the date ends and the date/time
/// separator begins, or `None` where Python finds no valid layout.
fn separator_location(bytes: &[u8], len: usize) -> Option<usize> {
    if len == 7 {
        return Some(7);
    }
    if bytes.get(4) == Some(&b'-') {
        if bytes.get(5) == Some(&b'W') {
            if len < 8 {
                return None;
            }
            if len > 8 && bytes[8] == b'-' {
                if len == 9 {
                    return None;
                }
                if len > 10 && is_digit(bytes[10]) {
                    return Some(8);
                }
                return Some(10);
            }
            return Some(8);
        }
        return Some(10);
    }
    if bytes.get(4) == Some(&b'W') {
        let mut index = 7;
        while index < len && is_digit(bytes[index]) {
            index += 1;
        }
        if index < 9 {
            return Some(index);
        }
        return Some(if index % 2 == 0 { 7 } else { 8 });
    }
    Some(8)
}

/// `parse_isoformat_date`: `YYYY-MM-DD`, `YYYYMMDD`, and the ISO week forms,
/// with consistent separators, ending exactly at `end`.
fn parse_isoformat_date(bytes: &[u8], end: usize) -> Option<(i64, i64, i64)> {
    let (year, mut position) = parse_digits(bytes, 0, 4)?;
    let uses_separator = bytes.get(position) == Some(&b'-');
    if uses_separator {
        position += 1;
    }
    if bytes.get(position) == Some(&b'W') {
        position += 1;
        let (iso_week, after) = parse_digits(bytes, position, 2)?;
        position = after;
        let iso_day = if position < end {
            if uses_separator {
                if bytes.get(position) != Some(&b'-') {
                    return None;
                }
                position += 1;
            }
            let (day, after) = parse_digits(bytes, position, 1)?;
            position = after;
            day
        } else {
            1
        };
        if position != end {
            return None;
        }
        let (year, month, day) = iso_to_ymd(year, iso_week, iso_day)?;
        check_date_args(year, month, day)?;
        return Some((year, month, day));
    }
    let (month, after) = parse_digits(bytes, position, 2)?;
    position = after;
    if uses_separator {
        if bytes.get(position) != Some(&b'-') {
            return None;
        }
        position += 1;
    }
    let (day, after) = parse_digits(bytes, position, 2)?;
    position = after;
    if position != end {
        return None;
    }
    // The calendar date is returned unchecked: Python validates it after the
    // `24:00` rollover, which needs the raw day.
    Some((year, month, day))
}

/// `parse_isoformat_time`: the time components plus an optional offset.
fn parse_isoformat_time(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Option<(i64, i64, i64, i64, Option<i128>)> {
    let mut tzinfo = start;
    while tzinfo < end {
        if matches!(bytes[tzinfo], b'Z' | b'+' | b'-') {
            break;
        }
        tzinfo += 1;
    }
    let (hour, minute, second, micros, leftover) = parse_hh_mm_ss_ff(bytes, start, tzinfo)?;
    if tzinfo == end {
        if leftover {
            return None;
        }
        return Some((hour, minute, second, micros, None));
    }
    if bytes[tzinfo] == b'Z' {
        if tzinfo + 1 != end {
            return None;
        }
        return Some((hour, minute, second, micros, Some(0)));
    }
    let sign: i128 = if bytes[tzinfo] == b'-' { -1 } else { 1 };
    let (tz_hour, tz_minute, tz_second, tz_micros, tz_leftover) =
        parse_hh_mm_ss_ff(bytes, tzinfo + 1, end)?;
    if tz_leftover {
        return None;
    }
    let total = (i128::from(tz_hour) * 3600 + i128::from(tz_minute) * 60 + i128::from(tz_second))
        * MICROS_PER_SECOND
        + i128::from(tz_micros);
    // `timezone()` only accepts offsets strictly inside one day.
    if total >= MICROS_PER_DAY {
        return None;
    }
    Some((hour, minute, second, micros, Some(total * sign)))
}

/// `parse_hh_mm_ss_ff`: `[HH[:?MM[:?SS[.ffffff]]]]`, where the components are
/// either all separated or all bare. Returns the leftover flag: true when the
/// time stopped before `end`, which is how Python consumes the single character
/// in front of an offset.
fn parse_hh_mm_ss_ff(bytes: &[u8], start: usize, end: usize) -> Option<(i64, i64, i64, i64, bool)> {
    let mut values = [0_i64; 3];
    let mut position = start;
    let mut has_separator = true;
    for index in 0..3 {
        let (value, after) = parse_digits(bytes, position, 2)?;
        values[index] = value;
        position = after;
        let separator = bytes.get(position).copied().unwrap_or(0);
        position += 1;
        if index == 0 {
            has_separator = separator == b':';
        }
        if separator == b'.' || separator == b',' {
            if index < 2 || position >= end {
                return None;
            }
            break;
        }
        if position >= end {
            return Some((values[0], values[1], values[2], 0, separator != 0));
        }
        if has_separator && separator == b':' {
            if index == 2 {
                return None;
            }
        } else if has_separator {
            return None;
        } else {
            position -= 1;
        }
    }
    let remaining = end.saturating_sub(position);
    let to_parse = remaining.min(6);
    if to_parse == 0 {
        return None;
    }
    let (mut micros, after) = parse_digits(bytes, position, to_parse)?;
    position = after;
    if to_parse < 6 {
        const CORRECTION: [i64; 5] = [100_000, 10_000, 1_000, 100, 10];
        micros *= CORRECTION[to_parse - 1];
    }
    while bytes.get(position).is_some_and(u8::is_ascii_digit) {
        position += 1;
    }
    Some((
        values[0],
        values[1],
        values[2],
        micros,
        position != bytes.len(),
    ))
}

/// `iso_to_ymd`: the calendar date an ISO year, week and weekday names.
fn iso_to_ymd(iso_year: i64, iso_week: i64, iso_day: i64) -> Option<(i64, i64, i64)> {
    if !(1..=9999).contains(&iso_year) {
        return None;
    }
    if !(1..=53).contains(&iso_week) {
        return None;
    }
    // 0 is Monday. ISO years have 53 weeks only when they start on a Thursday,
    // or on a Wednesday of a leap year.
    let first_weekday = weekday(iso_year, 1, 1);
    if iso_week == 53 && !(first_weekday == 3 || (first_weekday == 2 && is_leap(iso_year))) {
        return None;
    }
    if !(1..=7).contains(&iso_day) {
        return None;
    }
    // `iso_week1_monday`: the Monday that starts ISO week 1.
    let mut week_one_monday = ymd_to_ord(iso_year, 1, 1) - first_weekday;
    if first_weekday > 3 {
        week_one_monday += 7;
    }
    let ordinal = week_one_monday + (iso_week - 1) * 7 + iso_day - 1;
    let days = i128::from(ordinal) - ORDINAL_EPOCH_OFFSET;
    let (year, month, day) = civil_from_days(days);
    Some((year as i64, month as i64, day as i64))
}

/// Days from 0001-01-01 to 1970-01-01, as a 1-based ordinal offset.
const ORDINAL_EPOCH_OFFSET: i128 = 719_163;

fn ymd_to_ord(year: i64, month: i64, day: i64) -> i64 {
    days_from_civil(year, month, day) + 719_163
}

fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (ymd_to_ord(year, month, day) + 6).rem_euclid(7)
}

fn check_date_args(year: i64, month: i64, day: i64) -> Option<()> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    (1..=days_in_month(year, month))
        .contains(&day)
        .then_some(())
}

/// Python's `24:00` rollover for an in-range month and a day the month holds.
fn next_midnight(year: i64, month: i64, day: i64, last_day: i64) -> (i64, i64, i64) {
    let mut day = day + 1;
    let mut month = month;
    let mut year = year;
    if day > last_day {
        day = 1;
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }
    (year, month, day)
}

fn is_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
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

/// Exactly `count` ASCII digits at `start`, and the position after them.
fn parse_digits(bytes: &[u8], start: usize, count: usize) -> Option<(i64, usize)> {
    let digits = bytes.get(start..start.checked_add(count)?)?;
    let mut value = 0_i64;
    for byte in digits {
        if !is_digit(*byte) {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
    }
    Some((value, start + count))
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
            // Python allows one whitespace character in front of the offset.
            ("2026-08-02T12:00:00 +09:00", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T12:00 +0900", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T12\t+09", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T12:00:00\n+09:00", "2026-08-02T03:00:00+00:00"),
            ("2026-08-02T24:00+09:00", "2026-08-02T15:00:00+00:00"),
            // Python rolls `24:00` over before it validates the day, so a zero
            // day advances and the month's last day advances the month.
            ("2026-07-00T24:00:00+00:00", "2026-07-01T00:00:00+00:00"),
            ("2026-08-00T24:00:00+00:00", "2026-08-01T00:00:00+00:00"),
            ("20260700T240000+0900", "2026-06-30T15:00:00+00:00"),
            ("2026-01-31T24:00:00+00:00", "2026-02-01T00:00:00+00:00"),
            ("2026-02-28T24:00:00+00:00", "2026-03-01T00:00:00+00:00"),
            ("2024-02-29T24:00:00+00:00", "2024-03-01T00:00:00+00:00"),
            ("2026-12-31T24:00:00+00:00", "2027-01-01T00:00:00+00:00"),
            // The rollover happens before the year is validated, so year 0's
            // last day becomes the first representable day.
            ("0000-12-31T24:00:00+00:00", "0001-01-01T00:00:00+00:00"),
            // Any single character separates the date from the time, digits too.
            ("2026-08-02200+09:00", "2026-08-01T15:00:00+00:00"),
            (
                "2026-08-02\u{e9}12:00:00+09:00",
                "2026-08-02T03:00:00+00:00",
            ),
            // ISO week dates are ISO dates Python accepts.
            ("2026-W31-6T12:00:00+09:00", "2026-08-01T03:00:00+00:00"),
            ("2026W316T120000+0900", "2026-08-01T03:00:00+00:00"),
            ("2026-W53-1T12:00:00+09:00", "2026-12-28T03:00:00+00:00"),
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
            // The day is validated after the `24:00` rollover, so a day past
            // the month's length stays invalid.
            "2026-01-32T24:00:00+00:00",
            "2026-02-29T24:00:00+00:00",
            // The year and month are validated after the rollover: an
            // out-of-range month never rolls, and year 0 without a rollover
            // into year 1 stays invalid.
            "2026-13-28T24:00:00+00:00",
            "2026-00-28T24:00:00+00:00",
            "0000-01-31T24:00:00+00:00",
            "9999-12-31T24:00:00+00:00",
            // `24:00` carries no minutes, seconds, or microseconds.
            "2026-08-02T24:00:01+00:00",
            "2026-08-02T24:01:00+00:00",
            // Separators are all-or-none in the date, time, and offset.
            "2026-0802",
            "202608-02",
            "2026-08-02T12:0000",
            "2026-08-02T1200:00",
            "2026-08-02T12:00:00+09:0000",
            "2026-08-02T12:00:00+0900:30",
            // Only one character may sit in front of the offset.
            "2026-08-02T12:00:00  +09:00",
            // Week 53 exists only in years Python accepts it in.
            "2024-W53-7T12:00:00+09:00",
            "2026-W54-1T12:00:00+09:00",
            // `astimezone()` overflows outside Python's representable range.
            "0001-01-01T00:00:00+09:00",
            "9999-12-31T23:59:59-09:00",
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
