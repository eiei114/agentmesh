//! Log-aware daemon log health classification (unstable).
//!
//! This crate ports the daemon-log group of
//! `log_aware_token_efficiency_common.py`: the constants `HEARTBEAT_PATTERNS`,
//! `RECONNECT_PATTERNS`, `ERROR_PATTERNS` and `WARNING_PATTERNS`,
//! `_classify_daemon_line`, `_daemon_line_timestamp` and the deterministic core
//! of `analyze_daemon_health` (counts, warnings, `findings`, `heartbeat_noise`,
//! scope counters and `time_scope_status`). Result documents, counter names,
//! warning order, the `time_scope_status` expression and every `findings`
//! field match Python. Python remains authoritative until a separate owner
//! decision switches a controller.
//!
//! Log discovery and reading (`_daemon_log_paths`, the byte budget, seeking and
//! the read-failure warnings) stay outside the crate: a request carries the log
//! lines or tail text the wrapper already read, plus `log_bytes_scanned`,
//! `log_scan_truncated`, `daemon_status`, the online runtimes and any read
//! warnings. The library and the stdio binary therefore open no file, run no
//! shell, make no network request, call no Multica command and touch no Git.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Message for a request the port cannot interpret, as in the other ports.
const MALFORMED: &str = "malformed input value";

/// `[pattern.pattern for pattern in HEARTBEAT_PATTERNS]`, in module order.
const HEARTBEAT_PATTERNS: [&str; 3] = ["heartbeat", "ping", "keep-?alive"];
/// `[pattern.pattern for pattern in RECONNECT_PATTERNS]`, in module order.
const RECONNECT_PATTERNS: [&str; 2] = ["reconnect", "connection (?:lost|reset|closed)"];
/// `[pattern.pattern for pattern in ERROR_PATTERNS]`, in module order.
const ERROR_PATTERNS: [&str; 3] = [r"\berror\b", r"\bfatal\b", r"\bpanic\b"];
/// `[pattern.pattern for pattern in WARNING_PATTERNS]`, in module order.
const WARNING_PATTERNS: [&str; 1] = [r"\bwarn(?:ing)?\b"];

/// The plain-line level tokens of the Python `re.search` alternation.
const LEVEL_TOKENS: [&str; 11] = [
    "DBG", "INF", "WRN", "ERR", "FTL", "PNC", "DEBUG", "INFO", "WARN", "ERROR", "FATAL",
];
/// Level tokens that make a plain line an `error`.
const ERROR_LEVELS: [&str; 5] = ["ERR", "FTL", "PNC", "ERROR", "FATAL"];
/// Level tokens that make a plain line a `warning`.
const WARNING_LEVELS: [&str; 2] = ["WRN", "WARN"];
/// `level` / `severity` values of a JSON envelope that make it an `error`.
const ERROR_SEVERITIES: [&str; 4] = ["error", "fatal", "panic", "err"];
/// `level` / `severity` values of a JSON envelope that make it a `warning`.
const WARNING_SEVERITIES: [&str; 3] = ["warn", "warning", "wrn"];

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
        "daemon_patterns" => Ok(json!({
            "heartbeat": patterns_value(&HEARTBEAT_PATTERNS),
            "reconnect": patterns_value(&RECONNECT_PATTERNS),
            "error": patterns_value(&ERROR_PATTERNS),
            "warning": patterns_value(&WARNING_PATTERNS),
        })),
        "classify_daemon_line" => {
            let line = required_text(object, "line")?;
            Ok(match classify_daemon_line(&line) {
                Some(kind) => json!(kind.as_str()),
                None => Value::Null,
            })
        }
        "daemon_line_timestamp" => {
            let line = required_text(object, "line")?;
            Ok(match daemon_line_timestamp(&line) {
                Some(timestamp) => json!(timestamp.text),
                None => Value::Null,
            })
        }
        "analyze_daemon_health" => analyze_daemon_health(object),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn patterns_value(patterns: &[&str]) -> Value {
    Value::Array(patterns.iter().map(|pattern| json!(pattern)).collect())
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

fn optional_integer(object: &Map<String, Value>, key: &str) -> Result<Option<i64>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .map(Some)
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an integer"))),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be an integer"
        ))),
    }
}

/// The log lines a request carries: `lines` (already `text.splitlines()`)
/// wins over `text`, which is split the way `str.splitlines` splits.
fn request_lines(object: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    if let Some(value) = object.get("lines") {
        if !value.is_null() {
            let items = value
                .as_array()
                .ok_or_else(|| OpsError::invalid_request("lines must be an array of strings"))?;
            return items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        OpsError::invalid_request("lines must be an array of strings")
                    })
                })
                .collect();
        }
    }
    match object.get("text") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(split_lines(text)),
        Some(_) => Err(OpsError::invalid_request("text must be a string")),
    }
}

/// `str.splitlines` for the terminator set Python uses.
fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\n' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => lines.push(std::mem::take(&mut current)),
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                lines.push(std::mem::take(&mut current));
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Warnings the wrapper already collected, in its own order.
fn request_warnings(object: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    match object.get("warnings") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    OpsError::invalid_request("warnings must be an array of strings")
                })
            })
            .collect(),
        Some(_) => Err(OpsError::invalid_request(
            "warnings must be an array of strings",
        )),
    }
}

/// `sum(1 for item in runtimes if str(item.get("status") or "").lower() == "online")`,
/// or a count the caller already computed.
fn online_runtime_count(object: &Map<String, Value>) -> Result<i64, OpsError> {
    if let Some(value) = object.get("runtime_online") {
        if !value.is_null() {
            let runtimes = value.as_array().ok_or_else(|| {
                OpsError::invalid_request("runtime_online must be an array of runtime objects")
            })?;
            let mut count = 0_i64;
            for runtime in runtimes {
                let fields = runtime.as_object().ok_or_else(|| {
                    OpsError::invalid_request("runtime_online must be an array of runtime objects")
                })?;
                if python_text_or_empty(fields.get("status")).to_lowercase() == "online" {
                    count += 1;
                }
            }
            return Ok(count);
        }
    }
    Ok(optional_integer(object, "online_runtime_count")?.unwrap_or(0))
}

/// `str(value or "")` for a JSON scalar. A container never equals a level name
/// and never carries a timestamp, so it becomes the empty string.
fn python_text_or_empty(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => if *flag { "True" } else { "False" }.to_owned(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Array(items)) => python_repr_array(items),
        Some(Value::Object(fields)) => python_repr_object(fields),
    }
}

/// A best-effort `repr` of a JSON array, so a container value keeps the
/// keyword search Python would have run over its text.
fn python_repr_array(items: &[Value]) -> String {
    let inner: Vec<String> = items.iter().map(python_repr).collect();
    format!("[{}]", inner.join(", "))
}

/// A best-effort `repr` of a JSON object.
fn python_repr_object(fields: &Map<String, Value>) -> String {
    let inner: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{}: {}", python_repr_str(key), python_repr(value)))
        .collect();
    format!("{{{}}}", inner.join(", "))
}

fn python_repr(value: &Value) -> String {
    match value {
        Value::String(text) => python_repr_str(text),
        other => python_text_or_empty(Some(other)),
    }
}

fn python_repr_str(text: &str) -> String {
    let mut out = String::from("'");
    for character in text.chars() {
        match character {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            _ => out.push(character),
        }
    }
    out.push('\'');
    out
}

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

// ---------------------------------------------------------------- classification

/// The four line kinds `analyze_daemon_health` counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Error,
    Warning,
    Heartbeat,
    Reconnect,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Heartbeat => "heartbeat",
            Self::Reconnect => "reconnect",
        }
    }
}

/// `_classify_daemon_line`.
fn classify_daemon_line(line: &str) -> Option<Kind> {
    // Native daemon severity belongs to the envelope, not quoted worker output.
    if line.trim_start().starts_with('{') {
        let envelope: Value = serde_json::from_str(line).ok()?;
        return classify_envelope(&envelope);
    }
    let level = level_token(line);
    if let Some(token) = level {
        if ERROR_LEVELS.contains(&token) {
            return Some(Kind::Error);
        }
        if WARNING_LEVELS.contains(&token) {
            return Some(Kind::Warning);
        }
        if is_agent_output(line) {
            return None;
        }
    }
    if matches_heartbeat(line) {
        return Some(Kind::Heartbeat);
    }
    if matches_reconnect(line) {
        return Some(Kind::Reconnect);
    }
    if level.is_none() && matches_keyword(line, &ERROR_PATTERNS) {
        return Some(Kind::Error);
    }
    if level.is_none() && matches_warning_word(line) {
        return Some(Kind::Warning);
    }
    None
}

/// The JSON-envelope branch of `_classify_daemon_line`.
fn classify_envelope(envelope: &Value) -> Option<Kind> {
    let fields = envelope.as_object()?;
    let severity = match fields.get("level") {
        Some(value) if is_truthy(value) => python_text_or_empty(Some(value)),
        _ => python_text_or_empty(fields.get("severity")),
    }
    .to_lowercase();
    if ERROR_SEVERITIES.contains(&severity.as_str()) {
        return Some(Kind::Error);
    }
    if WARNING_SEVERITIES.contains(&severity.as_str()) {
        return Some(Kind::Warning);
    }
    // Do not inspect nested agent output or tool arguments for keywords.
    let message = match fields.get("message") {
        Some(value) if is_truthy(value) => python_text_or_empty(Some(value)),
        _ => python_text_or_empty(fields.get("msg")),
    };
    if is_agent_output(&message) {
        return None;
    }
    if matches_heartbeat(&message) {
        return Some(Kind::Heartbeat);
    }
    if matches_reconnect(&message) {
        return Some(Kind::Reconnect);
    }
    None
}

fn is_agent_output(text: &str) -> bool {
    let lowered = text.to_lowercase();
    lowered.contains("agent stderr") || lowered.contains("agent stdout")
}

/// The leftmost `(?:^|\s)(TOKEN)(?:\s|$)` match, as the token itself.
fn level_token(line: &str) -> Option<&'static str> {
    for word in line.split(char::is_whitespace) {
        if word.is_empty() {
            continue;
        }
        if let Some(token) = LEVEL_TOKENS.iter().find(|token| **token == word) {
            return Some(token);
        }
    }
    None
}

fn matches_heartbeat(text: &str) -> bool {
    let lowered = text.to_lowercase();
    lowered.contains("heartbeat")
        || lowered.contains("ping")
        || lowered.contains("keep-alive")
        || lowered.contains("keepalive")
}

fn matches_reconnect(text: &str) -> bool {
    let lowered = text.to_lowercase();
    lowered.contains("reconnect")
        || lowered.contains("connection lost")
        || lowered.contains("connection reset")
        || lowered.contains("connection closed")
}

fn matches_keyword(text: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pattern| match *pattern {
        r"\berror\b" => word_match_ci(text, "error"),
        r"\bfatal\b" => word_match_ci(text, "fatal"),
        r"\bpanic\b" => word_match_ci(text, "panic"),
        _ => false,
    })
}

/// `\bwarn(?:ing)?\b`.
fn matches_warning_word(text: &str) -> bool {
    let lowered = text.to_lowercase();
    let mut start = 0;
    while let Some(found) = lowered[start..].find("warn") {
        let begin = start + found;
        if lowered[..begin]
            .chars()
            .next_back()
            .is_none_or(|character| !is_word_char(character))
        {
            let rest = &lowered[begin + "warn".len()..];
            let after = rest.strip_prefix("ing").unwrap_or(rest);
            if after
                .chars()
                .next()
                .is_none_or(|character| !is_word_char(character))
            {
                return true;
            }
        }
        start = begin + lowered[begin..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// A `re.search(word)` where `word` is wrapped in `\b` on both sides.
fn word_match_ci(text: &str, word: &str) -> bool {
    let lowered = text.to_lowercase();
    let mut start = 0;
    while let Some(found) = lowered[start..].find(word) {
        let begin = start + found;
        let end = begin + word.len();
        let before_ok = lowered[..begin]
            .chars()
            .next_back()
            .is_none_or(|character| !is_word_char(character));
        let after_ok = lowered[end..]
            .chars()
            .next()
            .is_none_or(|character| !is_word_char(character));
        if before_ok && after_ok {
            return true;
        }
        start = begin + lowered[begin..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Python's `\w` for the word boundaries above.
fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

// ---------------------------------------------------------------- timestamps

/// A daemon log timestamp: Python's wall clock, its UTC offset and the
/// `isoformat()` text it would print.
struct DaemonTimestamp {
    wall_micros: i128,
    offset_micros: i128,
    text: String,
}

impl DaemonTimestamp {
    fn utc_micros(&self) -> i128 {
        self.wall_micros - self.offset_micros
    }
}

/// How `datetime.fromisoformat` saw a value.
enum IsoParse {
    /// A timezone-aware datetime, which is the only kind the port keeps.
    Aware(DaemonTimestamp),
    /// A dateless/naive value: Python parses it with `tzinfo is None`.
    Naive,
    /// `ValueError` from `fromisoformat`.
    Invalid,
}

/// `_daemon_line_timestamp`. A naive timestamp is undated, never assumed UTC.
fn daemon_line_timestamp(line: &str) -> Option<DaemonTimestamp> {
    let value = if line.trim_start().starts_with('{') {
        let envelope: Value = serde_json::from_str(line).ok()?;
        let fields = envelope.as_object()?;
        let picked = fields
            .get("time")
            .filter(|value| is_truthy(value))
            .or_else(|| fields.get("timestamp").filter(|value| is_truthy(value)))
            .or_else(|| fields.get("ts").filter(|value| is_truthy(value)));
        match picked {
            Some(value) => python_text_or_empty(Some(value)),
            None => String::new(),
        }
    } else {
        plain_timestamp_text(line)?.to_owned()
    };
    match parse_iso(&value.replace('Z', "+00:00")) {
        IsoParse::Aware(timestamp) => Some(timestamp),
        IsoParse::Naive | IsoParse::Invalid => None,
    }
}

/// The `^\s*(...)` plain-line capture Python then hands to `fromisoformat`.
fn plain_timestamp_text(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut cursor = line.len() - line.trim_start().len();
    let start = cursor;
    take_digits(bytes, &mut cursor, 4)?;
    if bytes.get(cursor) != Some(&b'-') {
        return None;
    }
    cursor += 1;
    take_digits(bytes, &mut cursor, 2)?;
    if bytes.get(cursor) != Some(&b'-') {
        return None;
    }
    cursor += 1;
    take_digits(bytes, &mut cursor, 2)?;
    match bytes.get(cursor) {
        Some(b'T' | b' ') => cursor += 1,
        _ => return None,
    }
    take_digits(bytes, &mut cursor, 2)?;
    if bytes.get(cursor) != Some(&b':') {
        return None;
    }
    cursor += 1;
    take_digits(bytes, &mut cursor, 2)?;
    if bytes.get(cursor) != Some(&b':') {
        return None;
    }
    cursor += 1;
    take_digits(bytes, &mut cursor, 2)?;
    if bytes.get(cursor) == Some(&b'.') {
        cursor += 1;
        let fraction_start = cursor;
        while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
        }
        if cursor == fraction_start {
            return None;
        }
    }
    match bytes.get(cursor) {
        Some(b'Z') => cursor += 1,
        Some(b'+' | b'-') => {
            cursor += 1;
            take_digits(bytes, &mut cursor, 2)?;
            if bytes.get(cursor) == Some(&b':') {
                cursor += 1;
            }
            take_digits(bytes, &mut cursor, 2)?;
        }
        _ => return None,
    }
    Some(&line[start..cursor])
}

fn take_digits(bytes: &[u8], cursor: &mut usize, width: usize) -> Option<i64> {
    let mut value = 0_i64;
    for _ in 0..width {
        let byte = *bytes.get(*cursor)?;
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
        *cursor += 1;
    }
    Some(value)
}

/// `datetime.fromisoformat`, for the extended ISO-8601 shapes a daemon log
/// carries: any single date/time separator, optional seconds and fraction, and
/// a `Z` or `±HH[:MM[:SS]]` offset. A value with no offset is naive.
fn parse_iso(text: &str) -> IsoParse {
    let bytes = text.as_bytes();
    let mut cursor = 0;
    let Some(year) = take_digits(bytes, &mut cursor, 4) else {
        return IsoParse::Invalid;
    };
    if bytes.get(cursor) != Some(&b'-') {
        return IsoParse::Invalid;
    }
    cursor += 1;
    let Some(month) = take_digits(bytes, &mut cursor, 2) else {
        return IsoParse::Invalid;
    };
    if bytes.get(cursor) != Some(&b'-') {
        return IsoParse::Invalid;
    }
    cursor += 1;
    let Some(day) = take_digits(bytes, &mut cursor, 2) else {
        return IsoParse::Invalid;
    };
    let Some(separator) = text.get(cursor..).and_then(|rest| rest.chars().next()) else {
        return if validated_days(year, month, day).is_some() {
            IsoParse::Naive
        } else {
            IsoParse::Invalid
        };
    };
    cursor += separator.len_utf8();
    let Some(hour) = take_digits(bytes, &mut cursor, 2) else {
        return IsoParse::Invalid;
    };
    if bytes.get(cursor) != Some(&b':') {
        return IsoParse::Invalid;
    }
    cursor += 1;
    let Some(minute) = take_digits(bytes, &mut cursor, 2) else {
        return IsoParse::Invalid;
    };
    let mut second = 0_i64;
    let mut micros = 0_i64;
    if bytes.get(cursor) == Some(&b':') {
        cursor += 1;
        let Some(value) = take_digits(bytes, &mut cursor, 2) else {
            return IsoParse::Invalid;
        };
        second = value;
        if matches!(bytes.get(cursor), Some(b'.' | b',')) {
            cursor += 1;
            let start = cursor;
            while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            let count = cursor - start;
            if count == 0 {
                return IsoParse::Invalid;
            }
            for index in 0..count.min(6) {
                micros = micros * 10 + i64::from(bytes[start + index] - b'0');
            }
            for _ in count.min(6)..6 {
                micros *= 10;
            }
        }
    }
    let offset_seconds = match bytes.get(cursor) {
        None => {
            return if validated_days(year, month, day).is_some()
                && (0..24).contains(&hour)
                && (0..60).contains(&minute)
                && (0..60).contains(&second)
                && (0..1_000_000).contains(&micros)
            {
                IsoParse::Naive
            } else {
                IsoParse::Invalid
            }
        }
        Some(b'Z' | b'z') => {
            cursor += 1;
            0_i64
        }
        Some(sign @ (b'+' | b'-')) => {
            let negative = *sign == b'-';
            cursor += 1;
            let Some(hours) = take_digits(bytes, &mut cursor, 2) else {
                return IsoParse::Invalid;
            };
            let mut minutes = 0_i64;
            let mut seconds = 0_i64;
            if bytes.get(cursor) == Some(&b':') {
                cursor += 1;
            }
            if bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                let Some(value) = take_digits(bytes, &mut cursor, 2) else {
                    return IsoParse::Invalid;
                };
                minutes = value;
                if bytes.get(cursor) == Some(&b':') {
                    cursor += 1;
                    let Some(value) = take_digits(bytes, &mut cursor, 2) else {
                        return IsoParse::Invalid;
                    };
                    seconds = value;
                }
            }
            let total = hours * 3600 + minutes * 60 + seconds;
            if negative {
                -total
            } else {
                total
            }
        }
        Some(_) => return IsoParse::Invalid,
    };
    if cursor != bytes.len() {
        return IsoParse::Invalid;
    }
    let Some(days) = validated_days(year, month, day) else {
        return IsoParse::Invalid;
    };
    if !(0..60).contains(&minute) || !(0..60).contains(&second) || !(0..1_000_000).contains(&micros)
    {
        return IsoParse::Invalid;
    }
    // Python reads hour 24 with a zero minute, second and microsecond as the
    // next day's midnight.
    let rollover = hour == 24;
    if rollover && (minute != 0 || second != 0 || micros != 0) {
        return IsoParse::Invalid;
    }
    if !rollover && !(0..24).contains(&hour) {
        return IsoParse::Invalid;
    }
    let hour = if rollover { 0 } else { hour };
    let days = days + i64::from(rollover);
    let seconds_of_day = i128::from(hour) * 3600 + i128::from(minute) * 60 + i128::from(second);
    let wall_micros = (i128::from(days) * 86_400 + seconds_of_day) * 1_000_000 + i128::from(micros);
    let offset_micros = i128::from(offset_seconds) * 1_000_000;
    IsoParse::Aware(DaemonTimestamp {
        wall_micros,
        offset_micros,
        text: format_iso(wall_micros, offset_micros),
    })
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

/// `datetime`'s validation of a date, as days since the epoch.
fn validated_days(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `datetime.isoformat()` for a wall clock and its offset.
fn format_iso(wall_micros: i128, offset_micros: i128) -> String {
    let seconds = wall_micros.div_euclid(1_000_000);
    let micros = wall_micros.rem_euclid(1_000_000);
    let days = i64::try_from(seconds.div_euclid(86_400)).unwrap_or(0);
    let second_of_day = i64::try_from(seconds.rem_euclid(86_400)).unwrap_or(0);
    let (year, month, day) = civil_from_days(days);
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{fraction}{}",
        second_of_day / 3600,
        (second_of_day / 60) % 60,
        second_of_day % 60,
        format_offset(offset_micros)
    )
}

fn format_offset(offset_micros: i128) -> String {
    let total = i64::try_from(offset_micros.div_euclid(1_000_000)).unwrap_or(0);
    let sign = if total < 0 { '-' } else { '+' };
    let absolute = total.abs();
    let hours = absolute / 3600;
    let minutes = (absolute / 60) % 60;
    let seconds = absolute % 60;
    if seconds == 0 {
        format!("{sign}{hours:02}:{minutes:02}")
    } else {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}")
    }
}

// ---------------------------------------------------------------- health

fn analyze_daemon_health(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let lines = request_lines(object)?;
    let bytes_scanned = optional_integer(object, "log_bytes_scanned")?.unwrap_or(0);
    let truncated = optional_flag(object, "log_scan_truncated")?.unwrap_or(false);
    let daemon_status =
        optional_text(object, "daemon_status")?.unwrap_or_else(|| "unknown".to_owned());
    let online_runtime_count = online_runtime_count(object)?;
    let mut warnings = request_warnings(object)?;
    let since = optional_bound(object, "since")?;
    let until = optional_bound(object, "until")?;
    if let (Some(since), Some(until)) = (&since, &until) {
        if since.utc_micros() > until.utc_micros() {
            return Err(OpsError::invalid_request(MALFORMED));
        }
    }
    let has_window = since.is_some() || until.is_some();

    let mut counts: Vec<(Kind, i64)> = Vec::new();
    let mut undated_count = 0_i64;
    let mut out_of_window_count = 0_i64;
    let mut scoped_line_count = 0_i64;
    for line in &lines {
        match daemon_line_timestamp(line) {
            None => {
                undated_count += 1;
                if has_window {
                    continue;
                }
            }
            Some(timestamp) => {
                let utc = timestamp.utc_micros();
                if since.as_ref().is_some_and(|bound| utc < bound.utc_micros())
                    || until.as_ref().is_some_and(|bound| utc > bound.utc_micros())
                {
                    out_of_window_count += 1;
                    continue;
                }
                scoped_line_count += 1;
            }
        }
        if let Some(kind) = classify_daemon_line(line) {
            bump(&mut counts, kind);
        }
    }
    if undated_count > 0 && has_window {
        warnings.push("undated_daemon_lines_excluded_from_time_window".to_owned());
    }
    if truncated {
        warnings.push("daemon_log_scan_partial_byte_budget".to_owned());
    }

    let error_count = count_of(&counts, Kind::Error);
    let reconnect_count = count_of(&counts, Kind::Reconnect);
    let heartbeat_count = count_of(&counts, Kind::Heartbeat);
    let mut findings: Vec<Value> = Vec::new();
    if !matches!(daemon_status.as_str(), "running" | "online") {
        findings.push(json!({
            "code": "daemon_not_running",
            "severity": "warning",
            "detail": {
                "daemon_status": daemon_status.clone(),
                "online_runtime_count": online_runtime_count,
            },
            "downgraded": false,
            "suggested_action": "Verify this host's daemon/runtime identity; unrelated online runtimes do not prove local health. Do not restart automatically.",
        }));
    }
    if reconnect_count >= 5 {
        findings.push(json!({
            "code": "daemon_reconnect_loop",
            "severity": "warning",
            "detail": { "reconnect_count": reconnect_count },
            "downgraded": false,
            "suggested_action": "Inspect daemon reconnect loops before treating workflow health as runtime failure.",
        }));
    }
    if error_count > 0 {
        findings.push(json!({
            "code": "daemon_error_noise",
            "severity": "warning",
            "detail": { "error_count": error_count },
            "downgraded": false,
            "suggested_action": "Investigate scoped daemon errors; online remote runtimes do not dismiss local errors.",
        }));
    }
    let heartbeat_noise = heartbeat_count >= 20 && error_count == 0 && reconnect_count == 0;
    let false_positive_patterns: Vec<&str> = Vec::new();
    let time_scope_status = if has_window {
        if undated_count > 0 && scoped_line_count == 0 {
            "unknown"
        } else if truncated || undated_count > 0 || !warnings.is_empty() {
            "partial"
        } else {
            "complete"
        }
    } else {
        "unscoped"
    };
    let mut log_counts = Map::new();
    for (kind, count) in &counts {
        log_counts.insert(kind.as_str().to_owned(), json!(count));
    }
    Ok(json!({
        "daemon_status": daemon_status,
        "online_runtime_count": online_runtime_count,
        "log_counts": Value::Object(log_counts),
        "heartbeat_noise": heartbeat_noise,
        "sample_lines": {},
        "log_scope": if has_window { "timestamp_window" } else { "bounded_tail_unscoped" },
        "since": since.as_ref().map_or(Value::Null, |bound| json!(bound.text)),
        "until": until.as_ref().map_or(Value::Null, |bound| json!(bound.text)),        "undated_line_count": undated_count,
        "out_of_window_line_count": out_of_window_count,
        "log_bytes_scanned": bytes_scanned,
        "log_scan_truncated": truncated,
        "scoped_line_count": scoped_line_count,
        "time_scope_status": time_scope_status,
        "findings": findings,
        "false_positive_patterns": false_positive_patterns,
        "warnings": warnings,
    }))
}

fn optional_bound(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<DaemonTimestamp>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => match parse_iso(text) {
            IsoParse::Aware(timestamp) => Ok(Some(timestamp)),
            // Python raises `ValueError` for a naive bound and for text it
            // cannot parse; the port reports both as a malformed request.
            IsoParse::Naive | IsoParse::Invalid => Err(OpsError::invalid_request(MALFORMED)),
        },
        Some(_) => Err(OpsError::invalid_request(format!("{key} must be a string"))),
    }
}

fn bump(counts: &mut Vec<(Kind, i64)>, kind: Kind) {
    if let Some(entry) = counts.iter_mut().find(|(seen, _)| *seen == kind) {
        entry.1 += 1;
    } else {
        counts.push((kind, 1));
    }
}

fn count_of(counts: &[(Kind, i64)], kind: Kind) -> i64 {
    counts
        .iter()
        .find(|(seen, _)| *seen == kind)
        .map_or(0, |(_, count)| *count)
}
