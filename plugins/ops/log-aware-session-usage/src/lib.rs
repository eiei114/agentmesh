//! Log-aware session usage and cost totals (unstable).
//!
//! This crate ports one deterministic group from
//! `log_aware_token_efficiency_common.py`: `session_id_from_path`,
//! `parse_session_timestamp`, `issue_key_from_workdir` together with
//! `ISSUE_WORKDIR_PATTERN`, `_session_in_window`, `extract_session_usage` and
//! the cost helpers `known_cost_usd`, `summarize_costs` and `format_cost_usd`.
//! Result documents, counters, warnings, model ordering and six-decimal cost
//! rounding match Python. Python remains authoritative until a separate owner
//! decision switches a controller.
//!
//! Session-file reading, `~/.multica` lookups and every other disk access stay
//! outside the crate: a request carries the facts the vault wrapper would have
//! taken from disk (the file name, its size, its lines and any stat or read
//! failure), so the library and the stdio binary are pure.

use std::cmp::Ordering;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// Message for a request the port cannot interpret, as in the other ports.
const MALFORMED: &str = "malformed input value";

/// `ISSUE_WORKDIR_PATTERN` from `log_aware_token_efficiency_common.py`.
const ISSUE_WORKDIR_PATTERN: &str = r"(?:^|/)([a-z][a-z0-9]*-\d+)(?:-[0-9a-f]{6,})?/workdir(?:/|$)";

/// `[pattern.pattern for pattern in TOOL_LOOP_PATTERNS]`, in module order.
const TOOL_LOOP_PATTERNS: [&str; 3] = [r"tool[_ -]?loop", "no progress", "stuck"];

/// Handle one request document and return the Python-shaped result.
///
/// Every request is an object with an `op` string; the operation table is in
/// the crate `README.md`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "issue_workdir_pattern" => Ok(json!({
            "pattern": ISSUE_WORKDIR_PATTERN,
            "ignore_case": true,
        })),
        "tool_loop_patterns" => Ok(Value::Array(
            TOOL_LOOP_PATTERNS.iter().map(|item| json!(item)).collect(),
        )),
        "session_id_from_path" => Ok(json!(path_stem(&required_text(object, "path")?))),
        "parse_session_timestamp" => {
            let path = required_text(object, "path")?;
            Ok(match session_timestamp_micros(&path) {
                Some(timestamp) => json!(format_utc_iso(timestamp)),
                None => Value::Null,
            })
        }
        "issue_key_from_workdir" => match issue_key_from_workdir(object.get("value"))? {
            Some(key) => Ok(json!(key)),
            None => Ok(Value::Null),
        },
        "session_in_window" => session_in_window(object),
        "known_cost_usd" => {
            let row = object
                .get("row")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("row must be an object"))?;
            match known_cost_usd(row) {
                Some(cost) => Ok(float_value(cost)),
                None => Ok(Value::Null),
            }
        }
        "summarize_costs" => {
            let rows = object
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("rows must be an array"))?;
            let rows = rows
                .iter()
                .map(|row| {
                    row.as_object()
                        .cloned()
                        .ok_or_else(|| OpsError::invalid_request(MALFORMED))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::Object(summarize_costs(&rows).to_value()?))
        }
        "format_cost_usd" => Ok(json!(format_cost_usd(object.get("value")))),
        "extract_session_usage" => extract_session_usage(object),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

// ---------------------------------------------------------------- request shapes

fn required_text(object: &Map<String, Value>, key: &str) -> Result<String, OpsError> {
    match object.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        _ => Err(OpsError::invalid_request(format!("{key} must be a string"))),
    }
}

fn optional_text(object: &Map<String, Value>, key: &str) -> Result<Option<String>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(OpsError::invalid_request(format!("{key} must be a string"))),
    }
}

fn optional_flag(object: &Map<String, Value>, key: &str) -> Result<Option<bool>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be a boolean"
        ))),
    }
}

// ---------------------------------------------------------------- Python scalars

/// Python truthiness for a JSON value.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Python `str(value)` for the scalars a session line can carry.
fn python_text(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(flag) => Ok(if *flag { "True" } else { "False" }.to_owned()),
        Value::Null => Ok("None".to_owned()),
        Value::Number(number) => Ok(number_text(number)),
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

fn number_text(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        value.to_string()
    } else if let Some(value) = number.as_u64() {
        value.to_string()
    } else {
        python_float_repr(number.as_f64().unwrap_or(f64::NAN))
    }
}

/// Python `int(value or 0)` for the usage counters.
fn python_int(value: Option<&Value>) -> Result<i128, OpsError> {
    let Some(value) = value else {
        return Ok(0);
    };
    if !is_truthy(value) {
        return Ok(0);
    }
    match value {
        Value::Null => Ok(0),
        Value::Bool(flag) => Ok(i128::from(u8::from(*flag))),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(i128::from(value))
            } else if let Some(value) = number.as_u64() {
                Ok(i128::from(value))
            } else if let Some(value) = number.as_f64() {
                if value.is_finite() {
                    Ok(value.trunc() as i128)
                } else {
                    Err(OpsError::invalid_request(MALFORMED))
                }
            } else {
                Err(OpsError::invalid_request(MALFORMED))
            }
        }
        Value::String(text) => {
            parse_int_text(text).ok_or_else(|| OpsError::invalid_request(MALFORMED))
        }
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

/// Python `int(text)`: surrounding ASCII whitespace, an optional sign, digits,
/// and single underscores between digits. Anything else is rejected.
fn parse_int_text(text: &str) -> Option<i128> {
    let trimmed = text.trim_matches(|character: char| character.is_ascii_whitespace());
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_underscore = false;
    for (index, character) in digits.char_indices() {
        if character == '_' {
            if index == 0 || previous_underscore {
                return None;
            }
            previous_underscore = true;
            continue;
        }
        if !character.is_ascii_digit() {
            return None;
        }
        previous_underscore = false;
        value = value
            .checked_mul(10)?
            .checked_add(i128::from(character as u8 - b'0'))?;
    }
    if previous_underscore {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// Python `repr(float)`: shortest round-trip digits with Python's fixed and
/// exponent notation thresholds.
fn python_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let mut out = String::new();
    if value.is_sign_negative() {
        out.push('-');
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
    let point = exponent + 1;
    if (-3..=16).contains(&point) {
        if point <= 0 {
            out.push_str("0.");
            out.push_str(&"0".repeat(point.unsigned_abs() as usize));
            out.push_str(&digits);
        } else if point as usize >= digits.len() {
            out.push_str(&digits);
            out.push_str(&"0".repeat(point as usize - digits.len()));
            out.push_str(".0");
        } else {
            out.push_str(&digits[..point as usize]);
            out.push('.');
            out.push_str(&digits[point as usize..]);
        }
        return out;
    }
    out.push_str(&digits[..1]);
    if digits.len() > 1 {
        out.push('.');
        out.push_str(&digits[1..]);
    }
    out.push('e');
    let exponent = point - 1;
    out.push(if exponent < 0 { '-' } else { '+' });
    let magnitude = exponent.unsigned_abs();
    if magnitude < 10 {
        out.push('0');
    }
    out.push_str(&magnitude.to_string());
    out
}

/// Python `round(value, 6)` for the cost totals: correctly rounded on the
/// binary value, ties to even.
fn round6(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.6}").parse().unwrap_or(value)
}

fn float_value(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn int_value(value: i128) -> Result<Value, OpsError> {
    i64::try_from(value)
        .map(|value| json!(value))
        .map_err(|_| OpsError::failed("integer out of range"))
}

/// Python `float(text)` for cost text: surrounding whitespace allowed and a
/// non-finite result rejected by the caller.
fn parse_float_text(text: &str) -> Option<f64> {
    text.trim_matches(|character: char| character.is_ascii_whitespace())
        .parse::<f64>()
        .ok()
}

// ---------------------------------------------------------------- paths

/// Split a path into its components the way the Windows `Path` used by the
/// generator does: both `/` and `\` separate, empty parts are dropped.
fn path_parts(path: &str) -> Vec<&str> {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect()
}

/// Python `Path(path).stem` for the supported shapes.
fn path_stem(path: &str) -> String {
    let parts = path_parts(path);
    let Some(name) = parts.last() else {
        return String::new();
    };
    let characters: Vec<char> = name.chars().collect();
    let mut start = 0;
    while start < characters.len() && characters[start] == '.' {
        start += 1;
    }
    match characters.iter().rposition(|character| *character == '.') {
        Some(position) if position >= start => characters[..position].iter().collect(),
        _ => name.to_string(),
    }
}

/// `session_id_from_path`.
fn session_id_from_path(path: &str) -> String {
    path_stem(path)
}

/// `issue_key_from_workdir`; `None` for a missing or falsy value.
fn issue_key_from_workdir(value: Option<&Value>) -> Result<Option<String>, OpsError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if !is_truthy(value) {
        return Ok(None);
    }
    let text = python_text(value)?;
    Ok(match_issue_workdir(&text))
}

/// `ISSUE_WORKDIR_PATTERN.search(...)` with `re.IGNORECASE`, on the lowercased
/// path, returning the uppercased issue key.
fn match_issue_workdir(text: &str) -> Option<String> {
    let normalized = text.replace('\\', "/");
    let lowered: Vec<char> = normalized.to_lowercase().chars().collect();
    for start in 0..lowered.len() {
        if start > 0 && lowered[start - 1] != '/' {
            continue;
        }
        if !lowered[start].is_ascii_lowercase() {
            continue;
        }
        let mut cursor = start + 1;
        while cursor < lowered.len()
            && (lowered[cursor].is_ascii_lowercase() || lowered[cursor].is_ascii_digit())
        {
            cursor += 1;
        }
        if lowered.get(cursor) != Some(&'-') {
            continue;
        }
        let mut digits_end = cursor + 1;
        if !lowered.get(digits_end).is_some_and(char::is_ascii_digit) {
            continue;
        }
        while lowered.get(digits_end).is_some_and(char::is_ascii_digit) {
            digits_end += 1;
        }
        if workdir_tail_matches(&lowered, digits_end, true)
            || workdir_tail_matches(&lowered, digits_end, false)
        {
            return Some(
                lowered[start..digits_end]
                    .iter()
                    .collect::<String>()
                    .to_uppercase(),
            );
        }
    }
    None
}

/// Match `(?:-[0-9a-f]{6,})?/workdir(?:/|$)` starting at `index`.
fn workdir_tail_matches(lowered: &[char], index: usize, with_hash: bool) -> bool {
    let mut cursor = index;
    if with_hash {
        if lowered.get(cursor) != Some(&'-') {
            return false;
        }
        cursor += 1;
        let mut hex_end = cursor;
        while lowered.get(hex_end).is_some_and(char::is_ascii_hexdigit) {
            hex_end += 1;
        }
        if hex_end.saturating_sub(cursor) < 6 {
            return false;
        }
        // The greedy `{6,}` tries the longest run first.
        for end in (cursor + 6..=hex_end).rev() {
            if workdir_literal(lowered, end) {
                return true;
            }
        }
        return false;
    }
    workdir_literal(lowered, cursor)
}

/// Match `/workdir(?:/|$)` starting at `index`.
fn workdir_literal(lowered: &[char], index: usize) -> bool {
    const LITERAL: [char; 8] = ['/', 'w', 'o', 'r', 'k', 'd', 'i', 'r'];
    if lowered.len() < index + LITERAL.len() {
        return false;
    }
    if lowered[index..index + LITERAL.len()] != LITERAL {
        return false;
    }
    matches!(lowered.get(index + LITERAL.len()), None | Some('/'))
}

// ---------------------------------------------------------------- timestamps

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Civil date for a count of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Microseconds since the epoch for a validated UTC date and time, or `None`
/// when Python's `datetime` would reject the fields.
#[allow(clippy::too_many_arguments)]
fn utc_micros(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    micros: i64,
) -> Option<i128> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return None;
    }
    let days = i128::from(days_from_civil(year, month, day));
    let seconds = i128::from(hour) * 3600 + i128::from(minute) * 60 + i128::from(second);
    Some((days * 86_400 + seconds) * 1_000_000 + i128::from(micros))
}

/// `parse_session_timestamp`: `^(\d{8})T(\d{6})` on the file stem, parsed as a
/// UTC datetime.
fn session_timestamp_micros(path: &str) -> Option<i128> {
    let stem = session_id_from_path(path);
    let characters: Vec<char> = stem.chars().collect();
    if characters.len() < 15 {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let mut value = 0_i64;
        for character in &characters[range] {
            let digit = character.to_digit(10)?;
            value = value * 10 + i64::from(digit);
        }
        Some(value)
    };
    if characters[8] != 'T' {
        return None;
    }
    let year = digits(0..4)?;
    let month = digits(4..6)?;
    let day = digits(6..8)?;
    let hour = digits(9..11)?;
    let minute = digits(11..13)?;
    let second = digits(13..15)?;
    utc_micros(year, month, day, hour, minute, second, 0)
}

/// `datetime.isoformat()` for a UTC instant with no microseconds.
fn format_utc_iso(micros: i128) -> String {
    let seconds = micros.div_euclid(1_000_000);
    let days = i64::try_from(seconds.div_euclid(86_400)).unwrap_or(0);
    let second_of_day = i64::try_from(seconds.rem_euclid(86_400)).unwrap_or(0);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        second_of_day / 3600,
        (second_of_day / 60) % 60,
        second_of_day % 60
    )
}

/// `datetime.fromisoformat` for an ISO-8601 timestamp carrying an offset.
fn parse_iso_micros(text: &str) -> Result<i128, OpsError> {
    let invalid = || OpsError::invalid_request("invalid timestamp");
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return Err(invalid());
    }
    let digits = |range: std::ops::Range<usize>| -> Result<i64, OpsError> {
        let mut value = 0_i64;
        for byte in &bytes[range] {
            if !byte.is_ascii_digit() {
                return Err(invalid());
            }
            value = value * 10 + i64::from(byte - b'0');
        }
        Ok(value)
    };
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b't') {
        return Err(invalid());
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return Err(invalid());
    }
    let year = digits(0..4)?;
    let month = digits(5..7)?;
    let day = digits(8..10)?;
    let hour = digits(11..13)?;
    let minute = digits(14..16)?;
    let second = digits(17..19)?;
    let mut cursor = 19;
    let mut micros = 0_i64;
    if bytes.get(cursor) == Some(&b'.') {
        cursor += 1;
        let start = cursor;
        while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
        }
        let count = cursor - start;
        if count == 0 || count > 6 {
            return Err(invalid());
        }
        for byte in &bytes[start..cursor] {
            micros = micros * 10 + i64::from(byte - b'0');
        }
        for _ in count..6 {
            micros *= 10;
        }
    }
    let offset_seconds = match bytes.get(cursor) {
        Some(b'Z') | Some(b'z') => {
            cursor += 1;
            0
        }
        Some(sign @ (b'+' | b'-')) => {
            let negative = *sign == b'-';
            cursor += 1;
            let hour_start = cursor;
            while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            if cursor - hour_start != 2 {
                return Err(invalid());
            }
            let offset_hours = digits(hour_start..cursor)?;
            if bytes.get(cursor) == Some(&b':') {
                cursor += 1;
            }
            let minute_start = cursor;
            while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            if cursor - minute_start != 2 {
                return Err(invalid());
            }
            let offset_minutes = digits(minute_start..cursor)?;
            let total = offset_hours * 3600 + offset_minutes * 60;
            if negative {
                -total
            } else {
                total
            }
        }
        _ => return Err(invalid()),
    };
    if cursor != bytes.len() {
        return Err(invalid());
    }
    let micros = utc_micros(year, month, day, hour, minute, second, micros).ok_or_else(invalid)?;
    Ok(micros - i128::from(offset_seconds) * 1_000_000)
}

/// `_session_in_window`: the file-name timestamp wins over the file mtime, and
/// a missing mtime means the stat failed, which is outside the window.
fn session_in_window(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let path = required_text(object, "path")?;
    let mtime = match object.get("mtime") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => number.as_f64().filter(|value| value.is_finite()),
        Some(_) => return Err(OpsError::invalid_request("mtime must be a number")),
    };
    let since = optional_text(object, "since")?
        .map(|text| parse_iso_micros(&text))
        .transpose()?;
    let until = optional_text(object, "until")?
        .map(|text| parse_iso_micros(&text))
        .transpose()?;
    let Some(mtime) = mtime else {
        return Ok(json!(false));
    };
    let mtime_micros = (mtime * 1_000_000.0).round() as i128;
    let parsed = session_timestamp_micros(&path).unwrap_or(mtime_micros);
    if since.is_some_and(|since| parsed < since) {
        return Ok(json!(false));
    }
    if until.is_some_and(|until| parsed > until) {
        return Ok(json!(false));
    }
    Ok(json!(true))
}

// ---------------------------------------------------------------- costs

fn metering_status_is_unknown(row: &Map<String, Value>) -> bool {
    row.get("metering_status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "unpriced" | "unknown" | "unreported"))
}

fn cost_status_blocks(row: &Map<String, Value>) -> bool {
    row.get("cost_status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "unknown" | "partial" | "unpriced"))
}

/// `known_cost_usd`: never reads absent pricing, raw ticks or a token-bearing
/// zero as free.
fn known_cost_usd(row: &Map<String, Value>) -> Option<f64> {
    if metering_status_is_unknown(row) || cost_status_blocks(row) {
        return None;
    }
    let value = match row.get("estimated_cost_usd") {
        None | Some(Value::Null) => return None,
        Some(Value::Bool(_)) => return None,
        Some(Value::Number(number)) => number.as_f64()?,
        Some(Value::String(text)) => parse_float_text(text)?,
        Some(_) => return None,
    };
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    if value == 0.0
        && row.get("metering_status").and_then(Value::as_str) != Some("priced")
        && row.get("cost_status").and_then(Value::as_str) != Some("known")
    {
        return None;
    }
    Some(value)
}

/// The four cost fields `summarize_costs` returns.
struct CostSummary {
    estimated_cost_usd: Option<f64>,
    known_cost_usd: f64,
    /// Python's `sum([])` is the integer `0`, so the empty case stays an int.
    known_cost_usd_is_integer: bool,
    unknown_cost_record_count: i128,
    cost_status: &'static str,
}

impl CostSummary {
    fn to_value(&self) -> Result<Map<String, Value>, OpsError> {
        let mut fields = Map::new();
        fields.insert(
            "estimated_cost_usd".to_owned(),
            self.estimated_cost_usd.map_or(Value::Null, float_value),
        );
        fields.insert(
            "known_cost_usd".to_owned(),
            if self.known_cost_usd_is_integer {
                json!(0)
            } else {
                float_value(self.known_cost_usd)
            },
        );
        fields.insert(
            "unknown_cost_record_count".to_owned(),
            int_value(self.unknown_cost_record_count)?,
        );
        fields.insert("cost_status".to_owned(), json!(self.cost_status));
        Ok(fields)
    }
}

/// `summarize_costs`.
fn summarize_costs(rows: &[Map<String, Value>]) -> CostSummary {
    let costs: Vec<Option<f64>> = rows.iter().map(known_cost_usd).collect();
    let unknown = i128::try_from(costs.iter().filter(|cost| cost.is_none()).count()).unwrap_or(0);
    let mut subtotals: Vec<f64> = Vec::new();
    for (row, cost) in rows.iter().zip(costs.iter()) {
        if let Some(value) = cost {
            subtotals.push(*value);
        } else if row.get("cost_status").and_then(Value::as_str) == Some("partial") {
            // Nested aggregates keep their measured subtotal, never the
            // unmeasured total; raw ticks are deliberately not consulted.
            let mut probe = Map::new();
            probe.insert(
                "estimated_cost_usd".to_owned(),
                row.get("known_cost_usd").cloned().unwrap_or(Value::Null),
            );
            probe.insert("cost_status".to_owned(), json!("known"));
            if let Some(subtotal) = known_cost_usd(&probe) {
                subtotals.push(subtotal);
            }
        }
    }
    let known = round6(subtotals.iter().sum());
    let complete = !rows.is_empty() && unknown == 0;
    CostSummary {
        estimated_cost_usd: if complete { Some(known) } else { None },
        known_cost_usd: known,
        known_cost_usd_is_integer: subtotals.is_empty(),
        unknown_cost_record_count: unknown,
        cost_status: if complete {
            "known"
        } else if subtotals.is_empty() {
            "unknown"
        } else {
            "partial"
        },
    }
}

/// `format_cost_usd`: `"unknown"` for a missing value, otherwise `$` and the
/// Python f-string form of the value.
fn format_cost_usd(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return "unknown".to_owned();
    };
    match value {
        Value::Null => "unknown".to_owned(),
        other => format!("${}", python_text(other).unwrap_or_default()),
    }
}

// ---------------------------------------------------------------- usage rows

#[derive(Default, Clone, Copy)]
struct Usage {
    input: i128,
    output: i128,
    cache_read: i128,
    cache_write: i128,
    total: i128,
}

impl Usage {
    fn from_usage(usage: &Map<String, Value>) -> Result<Self, OpsError> {
        Ok(Self {
            input: python_int(usage.get("input"))?,
            output: python_int(usage.get("output"))?,
            cache_read: python_int(usage.get("cacheRead"))?,
            cache_write: python_int(usage.get("cacheWrite"))?,
            total: python_int(usage.get("totalTokens"))?,
        })
    }

    fn add(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.total += other.total;
    }
}

struct ModelRow {
    provider: String,
    model: String,
    usage_message_count: i128,
    totals: Usage,
    cost_total: f64,
    costs: Vec<Map<String, Value>>,
}

impl ModelRow {
    fn new(provider: String, model: String) -> Self {
        Self {
            provider,
            model,
            usage_message_count: 0,
            totals: Usage::default(),
            cost_total: 0.0,
            costs: Vec::new(),
        }
    }

    fn to_value(&self) -> Result<Value, OpsError> {
        let mut fields = Map::new();
        fields.insert("provider".to_owned(), json!(self.provider));
        fields.insert("model".to_owned(), json!(self.model));
        fields.insert(
            "usage_message_count".to_owned(),
            int_value(self.usage_message_count)?,
        );
        fields.insert("input_tokens".to_owned(), int_value(self.totals.input)?);
        fields.insert("output_tokens".to_owned(), int_value(self.totals.output)?);
        fields.insert(
            "cache_read_tokens".to_owned(),
            int_value(self.totals.cache_read)?,
        );
        fields.insert(
            "cache_write_tokens".to_owned(),
            int_value(self.totals.cache_write)?,
        );
        fields.insert("total_tokens".to_owned(), int_value(self.totals.total)?);
        // Python rounds the accumulated cost here and then overwrites it with
        // `summarize_costs`, so the rounded value only falls away again.
        fields.insert(
            "estimated_cost_usd".to_owned(),
            float_value(round6(self.cost_total)),
        );
        for (key, value) in summarize_costs(&self.costs).to_value()? {
            fields.insert(key, value);
        }
        Ok(Value::Object(fields))
    }
}

// ---------------------------------------------------------------- extraction

struct State {
    session_id: String,
    session_file: String,
    size_bytes: i128,
    line_count: i128,
    malformed_line_count: i128,
    usage_message_count: i128,
    missing_usage: bool,
    totals: Usage,
    model_provider: Option<String>,
    model_name: Option<String>,
    session_uuid: Option<String>,
    session_cwd: Option<String>,
    issue_key: Option<String>,
    thinking_level: Option<String>,
    usage_by_model: Vec<ModelRow>,
    message_costs: Vec<Map<String, Value>>,
    warnings: Vec<String>,
    tool_loop_indicators: Vec<String>,
}

impl State {
    fn new(session_id: String, session_file: String) -> Self {
        Self {
            session_id,
            session_file,
            size_bytes: 0,
            line_count: 0,
            malformed_line_count: 0,
            usage_message_count: 0,
            missing_usage: true,
            totals: Usage::default(),
            model_provider: None,
            model_name: None,
            session_uuid: None,
            session_cwd: None,
            issue_key: None,
            thinking_level: None,
            usage_by_model: Vec::new(),
            message_costs: Vec::new(),
            warnings: Vec::new(),
            tool_loop_indicators: Vec::new(),
        }
    }

    fn model_row(&mut self, provider: &str, model: &str) -> &mut ModelRow {
        let position = self
            .usage_by_model
            .iter()
            .position(|row| row.provider == provider && row.model == model);
        match position {
            Some(position) => &mut self.usage_by_model[position],
            None => {
                self.usage_by_model
                    .push(ModelRow::new(provider.to_owned(), model.to_owned()));
                let last = self.usage_by_model.len() - 1;
                &mut self.usage_by_model[last]
            }
        }
    }

    fn to_json(&self) -> Result<Value, OpsError> {
        let mut record = Map::new();
        record.insert("session_id".to_owned(), json!(self.session_id));
        record.insert("session_file".to_owned(), json!(self.session_file));
        record.insert("size_bytes".to_owned(), int_value(self.size_bytes)?);
        record.insert("line_count".to_owned(), int_value(self.line_count)?);
        record.insert(
            "malformed_line_count".to_owned(),
            int_value(self.malformed_line_count)?,
        );
        record.insert(
            "usage_message_count".to_owned(),
            int_value(self.usage_message_count)?,
        );
        record.insert("missing_usage".to_owned(), json!(self.missing_usage));
        record.insert("input_tokens".to_owned(), int_value(self.totals.input)?);
        record.insert("output_tokens".to_owned(), int_value(self.totals.output)?);
        record.insert(
            "cache_read_tokens".to_owned(),
            int_value(self.totals.cache_read)?,
        );
        record.insert(
            "cache_write_tokens".to_owned(),
            int_value(self.totals.cache_write)?,
        );
        record.insert("total_tokens".to_owned(), int_value(self.totals.total)?);
        for (key, value) in summarize_costs(&self.message_costs).to_value()? {
            record.insert(key, value);
        }
        record.insert(
            "model_provider".to_owned(),
            optional_json(&self.model_provider),
        );
        record.insert("model_name".to_owned(), optional_json(&self.model_name));
        record.insert("session_uuid".to_owned(), optional_json(&self.session_uuid));
        record.insert("session_cwd".to_owned(), optional_json(&self.session_cwd));
        record.insert("issue_key".to_owned(), optional_json(&self.issue_key));
        record.insert(
            "thinking_level".to_owned(),
            optional_json(&self.thinking_level),
        );
        // Python sorts by cost then tokens, both descending, keeping the
        // first-seen order of equal rows.
        let mut rows: Vec<&ModelRow> = self.usage_by_model.iter().collect();
        rows.sort_by(|left, right| {
            right
                .cost_total
                .partial_cmp(&left.cost_total)
                .unwrap_or(Ordering::Equal)
                .then_with(|| right.totals.total.cmp(&left.totals.total))
        });
        record.insert(
            "usage_by_model".to_owned(),
            Value::Array(
                rows.into_iter()
                    .map(ModelRow::to_value)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        );
        record.insert("warnings".to_owned(), json!(self.warnings));
        record.insert(
            "tool_loop_indicators".to_owned(),
            json!(self.tool_loop_indicators),
        );
        Ok(Value::Object(record))
    }
}

fn optional_json(value: &Option<String>) -> Value {
    value.as_ref().map_or(Value::Null, |text| json!(text))
}

/// `extract_session_usage` over the facts a request carries.
fn extract_session_usage(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let session_file = required_text(object, "session_file")?;
    let mut state = State::new(session_id_from_path(&session_file), session_file);
    if optional_flag(object, "exists")? == Some(false) {
        state.warnings.push("session_file_missing".to_owned());
        return state.to_json();
    }
    if let Some(reason) = optional_text(object, "stat_error")? {
        state.warnings.push(format!("session_stat_failed:{reason}"));
        return state.to_json();
    }
    state.size_bytes = python_int(object.get("size_bytes"))?;
    if let Some(reason) = optional_text(object, "read_error")? {
        state.warnings.push(format!("session_read_failed:{reason}"));
        return state.to_json();
    }
    let lines = request_lines(object)?;
    state.line_count = i128::try_from(lines.len()).unwrap_or(0);
    for line in &lines {
        absorb_line(&mut state, line)?;
    }
    if state.usage_message_count == 0 && state.malformed_line_count == 0 {
        state.warnings.push("missing_usage".to_owned());
    }
    if state.malformed_line_count > 0 {
        state
            .warnings
            .push(format!("malformed_lines={}", state.malformed_line_count));
    }
    state.to_json()
}

/// The session lines: either already split by the caller or split here.
fn request_lines(object: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    match object.get("lines") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| OpsError::invalid_request(MALFORMED))
            })
            .collect(),
        Some(_) => Err(OpsError::invalid_request("lines must be an array")),
        None => Ok(python_splitlines(
            optional_text(object, "text")?.unwrap_or_default().as_str(),
        )),
    }
}

/// Python `str.splitlines()`: every Unicode line boundary, and no trailing
/// empty line.
fn python_splitlines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                lines.push(std::mem::take(&mut current));
            }
            '\n' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => lines.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// One JSONL line: malformed lines are counted, session metadata and usage are
/// absorbed, and tool-loop indicators come from the serialized event.
fn absorb_line(state: &mut State, line: &str) -> Result<(), OpsError> {
    if line.trim().is_empty() {
        return Ok(());
    }
    let Ok(parsed) = serde_json::from_str::<Value>(line) else {
        state.malformed_line_count += 1;
        return Ok(());
    };
    let Value::Object(item) = parsed else {
        state.malformed_line_count += 1;
        return Ok(());
    };
    let item_type = match item.get("type") {
        None | Some(Value::Null) => String::new(),
        Some(value) if is_truthy(value) => python_text(value)?,
        Some(_) => String::new(),
    };
    match item_type.as_str() {
        "session" => {
            if let Some(uuid) = item.get("id").filter(|value| is_truthy(value)) {
                state.session_uuid = Some(python_text(uuid)?);
            }
            if let Some(cwd) = item.get("cwd").filter(|value| is_truthy(value)) {
                let cwd_text = python_text(cwd)?;
                state.issue_key = issue_key_from_workdir(Some(cwd))?;
                state.session_cwd = Some(cwd_text);
            }
        }
        "model_change" => {
            if let Some(provider) = item.get("provider").filter(|value| is_truthy(value)) {
                state.model_provider = Some(python_text(provider)?);
            }
            let model = item
                .get("modelId")
                .filter(|value| is_truthy(value))
                .or_else(|| item.get("model").filter(|value| is_truthy(value)));
            if let Some(model) = model {
                state.model_name = Some(python_text(model)?);
            }
        }
        "thinking_level_change" => {
            if let Some(level) = item.get("level").filter(|value| is_truthy(value)) {
                state.thinking_level = Some(python_text(level)?);
            }
        }
        _ => {}
    }
    // Python skips the rest of the line, indicators included, unless the
    // event carries a message object.
    let Some(Value::Object(message)) = item.get("message") else {
        return Ok(());
    };
    if let Some(Value::Object(usage)) = message.get("usage") {
        let counters = Usage::from_usage(usage)?;
        state.usage_message_count += 1;
        state.missing_usage = false;
        state.totals.add(counters);
        if let Some(provider) = message.get("provider").filter(|value| is_truthy(value)) {
            state.model_provider = Some(python_text(provider)?);
        }
        if let Some(model) = message.get("model").filter(|value| is_truthy(value)) {
            state.model_name = Some(python_text(model)?);
        }
        let provider = usage_identity(message.get("provider"), &state.model_provider);
        let model = usage_identity(message.get("model"), &state.model_name);
        let costs = usage.get("cost");
        let mut cost_record = Map::new();
        cost_record.insert(
            "estimated_cost_usd".to_owned(),
            match costs {
                Some(Value::Object(costs)) => costs.get("total").cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            },
        );
        cost_record.insert(
            "total_tokens".to_owned(),
            usage.get("totalTokens").cloned().unwrap_or(Value::Null),
        );
        cost_record.insert(
            "metering_status".to_owned(),
            usage.get("metering_status").cloned().unwrap_or(Value::Null),
        );
        let known = known_cost_usd(&cost_record).unwrap_or(0.0);
        state.message_costs.push(cost_record.clone());
        let row = state.model_row(&provider, &model);
        row.usage_message_count += 1;
        row.totals.add(counters);
        row.cost_total += known;
        row.costs.push(cost_record);
    }
    let content = python_dumps(&Value::Object(item));
    for pattern in TOOL_LOOP_PATTERNS {
        if pattern_matches(pattern, &content)
            && !state
                .tool_loop_indicators
                .iter()
                .any(|indicator| indicator == pattern)
        {
            state.tool_loop_indicators.push(pattern.to_owned());
        }
    }
    Ok(())
}

/// `str(message.get("provider") or record.get("model_provider") or "unknown")`.
fn usage_identity(value: Option<&Value>, fallback: &Option<String>) -> String {
    if let Some(value) = value.filter(|value| is_truthy(value)) {
        if let Ok(text) = python_text(value) {
            return text;
        }
    }
    fallback.clone().unwrap_or_else(|| "unknown".to_owned())
}

// ---------------------------------------------------------------- patterns

/// `pattern.search(text)` for the three `TOOL_LOOP_PATTERNS`, on `re.IGNORECASE`
/// terms.
fn pattern_matches(pattern: &str, text: &str) -> bool {
    match pattern {
        r"tool[_ -]?loop" => contains_tool_loop(text),
        other => text.to_lowercase().contains(other),
    }
}

/// `re.search(r"tool[_ -]?loop", text, re.IGNORECASE)`.
fn contains_tool_loop(text: &str) -> bool {
    let haystack: Vec<char> = text.to_lowercase().chars().collect();
    const HEAD: [char; 4] = ['t', 'o', 'o', 'l'];
    const TAIL: [char; 4] = ['l', 'o', 'o', 'p'];
    let mut start = 0;
    while start + HEAD.len() <= haystack.len() {
        if haystack[start..start + HEAD.len()] == HEAD {
            let rest = &haystack[start + HEAD.len()..];
            if rest.len() >= TAIL.len() && rest[..TAIL.len()] == TAIL {
                return true;
            }
            if rest.len() > TAIL.len()
                && matches!(rest[0], '_' | ' ' | '-')
                && rest[1..=TAIL.len()] == TAIL
            {
                return true;
            }
        }
        start += 1;
    }
    false
}

/// Python `json.dumps(value, ensure_ascii=False)`: `", "` and `": "` separators.
///
/// `serde_json` keeps object keys sorted, so the text matches Python when the
/// Python dict was built in sorted key order. The three tool-loop patterns are
/// word searches that no key order can move across a separator.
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
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", json_string(key), python_dumps(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(text) => json_string(text),
        Value::Number(number) => number_text(number),
        Value::Bool(flag) => (if *flag { "true" } else { "false" }).to_owned(),
        Value::Null => "null".to_owned(),
    }
}

/// Python `json.dumps` string escaping with `ensure_ascii=False`.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            other if (other as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", other as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_match_python_pathlib() {
        assert_eq!(path_stem("a.jsonl"), "a");
        assert_eq!(path_stem("a.tar.gz"), "a.tar");
        assert_eq!(path_stem(".bashrc"), ".bashrc");
        assert_eq!(path_stem("a."), "a");
        assert_eq!(path_stem("dir/a.jsonl"), "a");
        assert_eq!(path_stem("dir\\a.jsonl"), "a");
        assert_eq!(path_stem("a//b.jsonl"), "b");
        assert_eq!(path_stem(""), "");
        assert_eq!(path_stem("..."), "...");
    }

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(python_splitlines(""), Vec::<String>::new());
        assert_eq!(python_splitlines("a\n"), vec!["a".to_owned()]);
        assert_eq!(
            python_splitlines("a\n\nb"),
            vec!["a".to_owned(), String::new(), "b".to_owned()]
        );
        assert_eq!(
            python_splitlines("a\r\nb\u{2028}c"),
            vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
        );
    }

    #[test]
    fn float_repr_matches_python() {
        assert_eq!(python_float_repr(1.0), "1.0");
        assert_eq!(python_float_repr(0.02), "0.02");
        assert_eq!(python_float_repr(1e16), "1e+16");
        assert_eq!(python_float_repr(1e15), "1000000000000000.0");
        assert_eq!(python_float_repr(1e-5), "1e-05");
        assert_eq!(python_float_repr(0.0001), "0.0001");
        assert_eq!(python_float_repr(-0.0), "-0.0");
        assert_eq!(python_float_repr(1.5e300), "1.5e+300");
    }

    #[test]
    fn issue_keys_follow_the_pattern() {
        assert_eq!(
            match_issue_workdir("C:/ws/dot-1639-a1b2c3/workdir").as_deref(),
            Some("DOT-1639")
        );
        assert_eq!(
            match_issue_workdir("dot-4649/workdir").as_deref(),
            Some("DOT-4649")
        );
        assert_eq!(match_issue_workdir("/tmp/workdir"), None);
        assert_eq!(match_issue_workdir("dot-4649"), None);
    }

    #[test]
    fn empty_costs_keep_the_python_integer_zero() {
        let summary = summarize_costs(&[]);
        assert_eq!(
            summary.to_value().ok().map(Value::Object),
            Some(json!({
                "estimated_cost_usd": null,
                "known_cost_usd": 0,
                "unknown_cost_record_count": 0,
                "cost_status": "unknown",
            }))
        );
    }
}
