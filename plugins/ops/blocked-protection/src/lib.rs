//! Offline port of `blocked.py::protected_reason` and `blocked.py::fingerprint`.
//! No recovery actions are produced.

use std::borrow::Cow;
use std::collections::BTreeMap;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

mod python_word;

const FLAGS: &[(&str, &str)] = &[
    ("production_allowed", "protected:production_allowed"),
    ("release_allowed", "protected:release_allowed"),
    ("publish_allowed", "protected:publish_allowed"),
    ("deploy_allowed", "protected:deploy_allowed"),
    (
        "requires_human_approval",
        "protected:requires_human_approval",
    ),
    ("human_review_required", "protected:human_review_required"),
    (
        "risk_confirmation_required",
        "protected:risk_confirmation_required",
    ),
    ("risk_selected", "protected:risk_selected"),
    ("breaking_change", "protected:breaking_change"),
    ("security_sensitive", "protected:security_sensitive"),
    (
        "human_verification_required",
        "protected:human_verification_required",
    ),
];

const DEPENDENCY_CODES: &[&str] = &[
    "blocked_dependency",
    "dependency_blocked",
    "waiting_for_dependency",
];
const REVIEW_CODES: &[&str] = &[
    "ci_failed",
    "checks_failed",
    "verification_failed",
    "missing_verification",
    "review_changes_requested",
];
const SEEDED_PREFIXES: &[&str] = &[
    "pi-sdk-rollout:",
    "maintenance-quality-patrol:",
    "blocked-oss-repair:",
];
const TITLE_BLOCK_HINTS: &[&str] = &[
    "pending human input",
    "waiting on human",
    "needs decision",
    "pending approval",
    "requires human approval",
    "human confirmation",
    "unclear decision",
    "保留（人間確認）",
    "人間確認待ち",
    "承認待ち",
    "要判断",
];
const BLOCKER_HINTS: &[&str] = &[
    "human",
    "manual approval",
    "credential",
    "secret",
    "billing",
    "license decision",
    "publish",
    "deploy",
    "release approval",
    "人間",
    "認証",
    "承認",
    "課金",
];

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(num) => num.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(entries) => !entries.is_empty(),
    }
}

fn text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(s) => Cow::Borrowed(s),
        _ if !truthy(value) => Cow::Borrowed(""),
        _ => Cow::Owned(value.to_string()),
    }
}

fn protected_title(title: &str) -> bool {
    TITLE_BLOCK_HINTS.iter().any(|hint| title.contains(hint))
        || ["publish", "release", "deploy"].iter().any(|verb| {
            title.strip_prefix(verb).is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|ch| !python_word::is_word(ch))
            })
        })
}

/// Classify one issue, in the Python check order. `None` means no protection
/// matched, not that any recovery action is authorized.
pub fn protected_reason(issue: &Map<String, Value>) -> Result<Option<String>, OpsError> {
    let get = |key| metadata(issue, key, Value::Null);
    let reason = |code: &str| Ok(Some(code.to_owned()));

    if issue.get("status").and_then(Value::as_str) != Some("blocked") {
        return reason("not_blocked");
    }
    if get("scheduled_task_family") == "parallel-queue-worker-v1" {
        return reason("administrative_queue_worker_not_source");
    }
    let owner = get("work_owner");
    if owner.is_array() || owner.is_object() {
        return Err(OpsError::invalid_request("work_owner must be a scalar"));
    }
    if !matches!(owner.as_str(), Some("ai" | "multica"))
        || issue.get("assignee_type").and_then(Value::as_str) == Some("member")
    {
        return reason("not_ai_owned");
    }
    for (key, code) in FLAGS {
        if text(&get(key)).eq_ignore_ascii_case("true") {
            return reason(code);
        }
    }
    if get("pr_allowed").as_bool() == Some(false) {
        return reason("pr_not_allowed");
    }
    if SEEDED_PREFIXES
        .iter()
        .any(|prefix| text(&get("dedupe_key")).starts_with(prefix))
        && (get("verification_owner") != "agent"
            || get("pr_required").as_bool() != Some(true)
            || !truthy(&get("routed_agent")))
    {
        return reason("seeder_quarantine_incomplete");
    }
    if truthy(&get("sdk_wave_id")) && !truthy(&get("sdk_versions")) {
        return reason("sdk_versions_missing");
    }
    if issue
        .get("title")
        .is_some_and(|title| protected_title(&text(title).to_lowercase()))
    {
        return reason("protected_scope");
    }
    let wait = get("waiting_on");
    let blocker = format!("{} {}", text(&get("blocked_reason")), text(&wait)).to_lowercase();
    if BLOCKER_HINTS.iter().any(|hint| blocker.contains(hint)) {
        return reason("protected_blocker");
    }
    if truthy(&wait) {
        if wait.is_array() || wait.is_object() {
            return Err(OpsError::invalid_request(
                "nonempty waiting_on must be a scalar",
            ));
        }
        if !wait
            .as_str()
            .is_some_and(|code| DEPENDENCY_CODES.contains(&code) || REVIEW_CODES.contains(&code))
        {
            return reason("unknown_waiting_on");
        }
    }
    Ok(None)
}

const FINGERPRINT_KEYS: &[&str] = &[
    "work_owner",
    "pr_allowed",
    "blocked_reason",
    "waiting_on",
    "blocked_by_issue_ids",
    "blocked_by_local",
    "sdk_wave_id",
    "sdk_versions",
    "sdk_baseline_issue_id",
    "task_kind",
];

#[derive(Clone, Debug)]
enum PyValue {
    Null,
    Bool(bool),
    Int(String),
    Float(f64),
    String(String),
    Array(Vec<PyValue>),
    Object(BTreeMap<String, PyValue>),
}

impl PyValue {
    fn as_object(&self) -> Option<&BTreeMap<String, PyValue>> {
        match self {
            Self::Object(fields) => Some(fields),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[PyValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }
}

fn to_py_object(fields: &Map<String, Value>) -> BTreeMap<String, PyValue> {
    fields
        .iter()
        .map(|(key, value)| (key.clone(), to_py_value(value)))
        .collect()
}

fn to_py_value(value: &Value) -> PyValue {
    match value {
        Value::Null => PyValue::Null,
        Value::Bool(flag) => PyValue::Bool(*flag),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                PyValue::Int(value.to_string())
            } else if let Some(value) = number.as_u64() {
                PyValue::Int(value.to_string())
            } else {
                PyValue::Float(number.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::String(text) => PyValue::String(text.clone()),
        Value::Array(items) => PyValue::Array(items.iter().map(to_py_value).collect()),
        Value::Object(fields) => PyValue::Object(to_py_object(fields)),
    }
}

/// Nesting limit for the crate-local JSON decoder. This is a bounded-resource
/// safety limit, not Python `json`'s recursion ceiling: Python accepts deeper
/// documents until its interpreter recursion limit (and its metadata parser
/// falls back to the original string past that limit), while this port rejects
/// anything deeper than 128 levels. Exceeding this limit is never treated as
/// malformed metadata; callers fail the request closed with `invalid_request`
/// instead of silently dropping packed metadata. Lone surrogate escapes are
/// rejected the same way: Python's decoder accepts them, but Rust strings
/// cannot hold them.
const JSON_MAX_DEPTH: usize = 128;

#[derive(Debug)]
enum PyJsonError {
    /// Invalid JSON that Python's `json` decoder also rejects. Packed metadata
    /// falls back to the original string for these, matching `blocked.py`'s
    /// `parse_metadata_value`.
    Syntax(String),
    /// Valid JSON for Python that this bounded decoder cannot represent:
    /// lone surrogate escapes or nesting beyond `JSON_MAX_DEPTH`. Callers must
    /// fail closed instead of returning a fingerprint from degraded metadata.
    Unsupported(String),
}

impl PyJsonError {
    fn syntax(message: impl Into<String>) -> Self {
        Self::Syntax(message.into())
    }

    fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }

    fn message(&self) -> &str {
        match self {
            Self::Syntax(message) | Self::Unsupported(message) => message,
        }
    }
}

fn is_digit(byte: Option<u8>) -> bool {
    byte.is_some_and(|byte| byte.is_ascii_digit())
}

struct PyParser<'a> {
    text: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> PyParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            pos: 0,
            depth: 0,
        }
    }

    fn parse(mut self) -> Result<PyValue, PyJsonError> {
        let value = self.value()?;
        self.skip_ws();
        if self.pos != self.text.len() {
            return Err(PyJsonError::syntax(format!(
                "trailing characters at byte {}",
                self.pos
            )));
        }
        Ok(value)
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Result<PyValue, PyJsonError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(PyValue::String),
            Some(b't') => {
                self.literal("true")?;
                Ok(PyValue::Bool(true))
            }
            Some(b'f') => {
                self.literal("false")?;
                Ok(PyValue::Bool(false))
            }
            Some(b'n') => {
                self.literal("null")?;
                Ok(PyValue::Null)
            }
            // Python's json decoder accepts these non-standard literals by
            // default and json.dumps emits them unless allow_nan=False.
            Some(b'N') => {
                self.literal("NaN")?;
                Ok(PyValue::Float(f64::NAN))
            }
            Some(b'I') => {
                self.literal("Infinity")?;
                Ok(PyValue::Float(f64::INFINITY))
            }
            Some(b'-') => {
                if self.text[self.pos..].starts_with("-Infinity") {
                    self.pos += "-Infinity".len();
                    Ok(PyValue::Float(f64::NEG_INFINITY))
                } else {
                    self.number()
                }
            }
            Some(b'0'..=b'9') => self.number(),
            Some(_) => Err(PyJsonError::syntax(format!(
                "expected value at byte {}",
                self.pos
            ))),
            None => Err(PyJsonError::syntax("unexpected end of input")),
        }
    }

    fn literal(&mut self, expected: &str) -> Result<(), PyJsonError> {
        if self.text[self.pos..].starts_with(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err(PyJsonError::syntax(format!(
                "invalid literal at byte {}",
                self.pos
            )))
        }
    }

    fn object(&mut self) -> Result<PyValue, PyJsonError> {
        self.depth += 1;
        if self.depth > JSON_MAX_DEPTH {
            return Err(PyJsonError::unsupported(format!(
                "nesting deeper than {JSON_MAX_DEPTH} levels"
            )));
        }
        self.pos += 1;
        let mut fields = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(PyValue::Object(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(PyJsonError::syntax(format!(
                    "expected object key at byte {}",
                    self.pos
                )));
            }
            let key = self.string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(PyJsonError::syntax(format!(
                    "expected ':' at byte {}",
                    self.pos
                )));
            }
            self.pos += 1;
            let value = self.value()?;
            fields.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(PyValue::Object(fields));
                }
                _ => {
                    return Err(PyJsonError::syntax(format!(
                        "expected ',' or '}}' at byte {}",
                        self.pos
                    )));
                }
            }
        }
    }

    fn array(&mut self) -> Result<PyValue, PyJsonError> {
        self.depth += 1;
        if self.depth > JSON_MAX_DEPTH {
            return Err(PyJsonError::unsupported(format!(
                "nesting deeper than {JSON_MAX_DEPTH} levels"
            )));
        }
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(PyValue::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(PyValue::Array(items));
                }
                _ => {
                    return Err(PyJsonError::syntax(format!(
                        "expected ',' or ']' at byte {}",
                        self.pos
                    )));
                }
            }
        }
    }

    fn string(&mut self) -> Result<String, PyJsonError> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(PyJsonError::syntax("unterminated string"));
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(escape) = self.peek() else {
                        return Err(PyJsonError::syntax("unterminated escape"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.peek() != Some(b'\\')
                                    || self.text.as_bytes().get(self.pos + 1).copied() != Some(b'u')
                                {
                                    return Err(PyJsonError::unsupported(format!(
                                        "lone surrogate escape at byte {}",
                                        self.pos
                                    )));
                                }
                                self.pos += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    // Python keeps the high surrogate as a
                                    // lone code point before the next escape.
                                    return Err(PyJsonError::unsupported(format!(
                                        "lone surrogate escape at byte {}",
                                        self.pos
                                    )));
                                }
                                let code_point = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let ch = char::from_u32(code_point).ok_or_else(|| {
                                    PyJsonError::unsupported(
                                        "surrogate pair escape cannot be represented",
                                    )
                                })?;
                                out.push(ch);
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(PyJsonError::unsupported(format!(
                                    "lone surrogate escape at byte {}",
                                    self.pos
                                )));
                            } else {
                                let ch = char::from_u32(u32::from(code)).ok_or_else(|| {
                                    PyJsonError::unsupported(format!(
                                        "unicode escape U+{code:04X} cannot be represented"
                                    ))
                                })?;
                                out.push(ch);
                            }
                        }
                        _ => {
                            return Err(PyJsonError::syntax(format!(
                                "invalid escape at byte {}",
                                self.pos
                            )));
                        }
                    }
                }
                byte if byte < 0x20 => {
                    return Err(PyJsonError::syntax(format!(
                        "unescaped control character at byte {}",
                        self.pos
                    )));
                }
                _ => {
                    let ch = self.text[self.pos..]
                        .chars()
                        .next()
                        .ok_or_else(|| PyJsonError::syntax("invalid UTF-8"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u16, PyJsonError> {
        let Some(bytes) = self.text.as_bytes().get(self.pos..self.pos + 4) else {
            return Err(PyJsonError::syntax("incomplete unicode escape"));
        };
        let mut value = 0_u16;
        for &byte in bytes {
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => {
                    return Err(PyJsonError::syntax(format!(
                        "invalid unicode escape at byte {}",
                        self.pos
                    )));
                }
            };
            value = value * 16 + u16::from(digit);
        }
        self.pos += 4;
        Ok(value)
    }

    fn number(&mut self) -> Result<PyValue, PyJsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while is_digit(self.peek()) {
                    self.pos += 1;
                }
            }
            _ => {
                return Err(PyJsonError::syntax(format!(
                    "invalid number at byte {start}"
                )));
            }
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !is_digit(self.peek()) {
                return Err(PyJsonError::syntax(format!(
                    "invalid number at byte {start}"
                )));
            }
            while is_digit(self.peek()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !is_digit(self.peek()) {
                return Err(PyJsonError::syntax(format!(
                    "invalid number at byte {start}"
                )));
            }
            while is_digit(self.peek()) {
                self.pos += 1;
            }
        }
        let token = &self.text[start..self.pos];
        if is_float {
            let value = token.parse::<f64>().map_err(|_| {
                PyJsonError::unsupported(format!("number token cannot be decoded at byte {start}"))
            })?;
            Ok(PyValue::Float(value))
        } else {
            Ok(PyValue::Int(if token == "-0" {
                "0".to_owned()
            } else {
                token.to_owned()
            }))
        }
    }
}

fn parse_py_json(text: &str) -> Result<PyValue, PyJsonError> {
    PyParser::new(text).parse()
}

fn strip_metadata_text(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

fn parse_metadata_value(value: &PyValue) -> Result<PyValue, OpsError> {
    let PyValue::String(text) = value else {
        return Ok(value.clone());
    };
    let trimmed = strip_metadata_text(text);
    Ok(match trimmed {
        "" => PyValue::String(String::new()),
        "true" => PyValue::Bool(true),
        "false" => PyValue::Bool(false),
        _ if trimmed.starts_with(['[', '{'])
            || (trimmed.starts_with('"') && trimmed.ends_with('"')) =>
        {
            match parse_py_json(trimmed) {
                // Python's parse_metadata_value catches json.loads errors and
                // keeps the original string.
                Ok(parsed) => parsed,
                Err(PyJsonError::Syntax(_)) => value.clone(),
                Err(PyJsonError::Unsupported(reason)) => {
                    return Err(OpsError::invalid_request(format!(
                        "unsupported metadata JSON: {reason}"
                    )));
                }
            }
        }
        _ => value.clone(),
    })
}

fn metadata_py(
    issue: &BTreeMap<String, PyValue>,
    key: &str,
    default: PyValue,
) -> Result<PyValue, OpsError> {
    let issue = issue
        .get("issue")
        .and_then(PyValue::as_object)
        .unwrap_or(issue);
    match issue.get("metadata") {
        Some(PyValue::Object(values)) => {
            let value = values.get(key).cloned().unwrap_or(default);
            parse_metadata_value(&value)
        }
        Some(packed @ PyValue::String(_)) => match parse_metadata_value(packed)? {
            PyValue::Object(mut values) => {
                let value = values.remove(key).unwrap_or(default);
                parse_metadata_value(&value)
            }
            _ => Ok(default),
        },
        _ => Ok(default),
    }
}

/// Python `json.dumps(value, sort_keys=True, ensure_ascii=False)`: default
/// separators (`, ` and `: `), sorted keys, non-ASCII text left as is.
fn python_dumps(value: &PyValue, out: &mut String) {
    match value {
        PyValue::Null => out.push_str("null"),
        PyValue::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        PyValue::Int(text) => out.push_str(text),
        PyValue::Float(number) => out.push_str(&python_float_repr(*number)),
        PyValue::String(text) => python_string(text, out),
        PyValue::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                python_dumps(item, out);
            }
            out.push(']');
        }
        PyValue::Object(fields) => {
            out.push('{');
            for (index, (key, item)) in fields.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                python_string(key, out);
                out.push_str(": ");
                python_dumps(item, out);
            }
            out.push('}');
        }
    }
}

fn python_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            control if control < ' ' => {
                out.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

fn scientific_candidate(digits: &str, exponent: i32) -> String {
    if digits.len() == 1 {
        format!("{digits}e{exponent}")
    } else {
        format!("{}.{}e{exponent}", &digits[..1], &digits[1..])
    }
}

fn neighbor_scientific(digits: &str, exponent: i32, delta: i128) -> Option<String> {
    let width = digits.len();
    let mantissa = digits.parse::<u128>().ok()? as i128 + delta;
    if mantissa <= 0 {
        return None;
    }
    let mut mantissa = u128::try_from(mantissa).ok()?;
    let mut exponent = exponent;
    let max = 10_u128.checked_pow(u32::try_from(width).ok()?)?;
    let min = 10_u128.checked_pow(u32::try_from(width).ok()?.checked_sub(1)?)?;
    if mantissa >= max {
        mantissa /= 10;
        exponent += 1;
    } else if mantissa < min {
        mantissa *= 10;
        exponent -= 1;
    }
    let digits = format!("{mantissa:0width$}");
    Some(scientific_candidate(&digits, exponent))
}

/// Shortest round-trip digits as `d.ddde<exp>`. Python picks, among the
/// shortest strings that round-trip, the one closest to the true value, which
/// is the correctly rounded decimal at the smallest sufficient precision. Rust's
/// `{:e}` can break such ties differently, so search precisions explicitly and
/// check the neighboring decimal candidates at each precision.
fn shortest_scientific(value: f64) -> String {
    if value == 0.0 {
        return "0e0".to_owned();
    }
    for precision in 0..=16 {
        let candidate = format!("{value:.precision$e}");
        if candidate.parse::<f64>().is_ok_and(|back| back == value) {
            return candidate;
        }
        let Some((mantissa, exponent)) = candidate.split_once('e') else {
            continue;
        };
        let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
        let Ok(exponent) = exponent.parse::<i32>() else {
            continue;
        };
        for delta in [-1_i128, 1_i128] {
            if let Some(neighbor) = neighbor_scientific(&digits, exponent, delta) {
                if neighbor.parse::<f64>().is_ok_and(|back| back == value) {
                    return neighbor;
                }
            }
        }
    }
    format!("{value:e}")
}

/// Python `repr(float)`: shortest round-trip digits, fixed notation for
/// decimal exponents -4..=15 and `e+XX` notation outside it.
fn python_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .to_owned();
    }
    let mut out = String::new();
    if value.is_sign_negative() {
        out.push('-');
    }
    let scientific = shortest_scientific(value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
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
    if exponent.unsigned_abs() < 10 {
        out.push('0');
    }
    out.push_str(&exponent.unsigned_abs().to_string());
    out
}

fn fingerprint_value(
    issue: &BTreeMap<String, PyValue>,
    dependencies: &PyValue,
    runs: &[PyValue],
    prs: &PyValue,
) -> Result<String, OpsError> {
    let id = issue
        .get("id")
        .ok_or_else(|| OpsError::invalid_request("issue.id is required"))?;
    let field = |key: &str| issue.get(key).cloned().unwrap_or(PyValue::Null);
    let mut meta = BTreeMap::new();
    for key in FLAGS
        .iter()
        .map(|(flag, _)| *flag)
        .chain(FINGERPRINT_KEYS.iter().copied())
    {
        meta.insert(key.to_owned(), metadata_py(issue, key, PyValue::Null)?);
    }
    let mut reduced = Vec::new();
    for run in runs.iter().take(3) {
        let run = run
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("runs entries must be objects"))?;
        let mut item = BTreeMap::new();
        item.insert(
            "id".to_owned(),
            run.get("id").cloned().unwrap_or(PyValue::Null),
        );
        item.insert(
            "status".to_owned(),
            run.get("status").cloned().unwrap_or(PyValue::Null),
        );
        reduced.push(PyValue::Object(item));
    }
    let mut value = BTreeMap::new();
    value.insert("id".to_owned(), id.clone());
    value.insert("project".to_owned(), field("project_id"));
    value.insert("status".to_owned(), field("status"));
    value.insert("title".to_owned(), field("title"));
    value.insert("description".to_owned(), field("description"));
    value.insert("assignee".to_owned(), field("assignee_id"));
    value.insert("assignee_type".to_owned(), field("assignee_type"));
    value.insert("metadata".to_owned(), PyValue::Object(meta));
    value.insert("deps".to_owned(), dependencies.clone());
    value.insert("runs".to_owned(), PyValue::Array(reduced));
    value.insert("prs".to_owned(), prs.clone());
    let mut text = String::new();
    python_dumps(&PyValue::Object(value), &mut text);
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(hex[..24].to_owned())
}

/// The 24-hex-character recovery fingerprint of one blocked issue.
///
/// `runs` is reduced to `{id, status}` for its first three entries; every other
/// input is hashed as given. A missing `id` is an `invalid_request`.
pub fn fingerprint(
    issue: &Map<String, Value>,
    dependencies: &Value,
    runs: &[Value],
    prs: &Value,
) -> Result<String, OpsError> {
    let issue = to_py_object(issue);
    let dependencies = to_py_value(dependencies);
    let runs: Vec<PyValue> = runs.iter().map(to_py_value).collect();
    let prs = to_py_value(prs);
    fingerprint_value(&issue, &dependencies, &runs, &prs)
}

fn fingerprint_request_value(request: &BTreeMap<String, PyValue>) -> Result<Value, OpsError> {
    let issue = request
        .get("issue")
        .and_then(PyValue::as_object)
        .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
    let required = |key: &str| {
        request
            .get(key)
            .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))
    };
    let dependencies = required("dependencies")?;
    let prs = required("prs")?;
    let runs = required("runs")?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request("runs must be an array"))?;
    fingerprint_value(issue, dependencies, runs, prs).map(Value::String)
}

fn fingerprint_request(request: &Map<String, Value>) -> Result<Value, OpsError> {
    fingerprint_request_value(&to_py_object(request))
}

const FINGERPRINT_ENVELOPE_KEYS: &[&str] = &["issue", "dependencies", "runs", "prs"];

/// Select an operation envelope only when both its operation and an
/// operation-specific envelope field are present. A bare issue object that
/// merely carries an `op` field still goes through `protected_reason`. An outer
/// wrapper carrying both `op` and `issue` has the same shape as the envelope,
/// so it is necessarily treated as one.
fn value_envelope_op(object: &Map<String, Value>) -> Option<&'static str> {
    match object.get("op").and_then(Value::as_str) {
        Some("fingerprint")
            if FINGERPRINT_ENVELOPE_KEYS
                .iter()
                .any(|key| object.contains_key(*key)) =>
        {
            Some("fingerprint")
        }
        Some("protected_reason") if object.contains_key("issue") => Some("protected_reason"),
        _ => None,
    }
}

fn py_envelope_op(object: &BTreeMap<String, PyValue>) -> Option<&'static str> {
    match object.get("op").and_then(PyValue::as_str) {
        Some("fingerprint")
            if FINGERPRINT_ENVELOPE_KEYS
                .iter()
                .any(|key| object.contains_key(*key)) =>
        {
            Some("fingerprint")
        }
        Some("protected_reason") if object.contains_key("issue") => Some("protected_reason"),
        _ => None,
    }
}

/// Handle one deserialized request.
///
/// `{"op": "fingerprint", "issue", "dependencies", "runs", "prs"}` returns the
/// fingerprint string. `{"op": "protected_reason", "issue"}` and, as before, a
/// bare issue object return the protection reason string or null.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an issue object"))?;
    match value_envelope_op(object) {
        Some("fingerprint") => fingerprint_request(object),
        Some("protected_reason") => {
            let issue = object
                .get("issue")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
            Ok(protected_reason(issue)?.map_or(Value::Null, Value::String))
        }
        _ => Ok(protected_reason(object)?.map_or(Value::Null, Value::String)),
    }
}

/// Handle one request JSON text.
///
/// Fingerprint requests decode the raw text so JSON integer tokens that
/// `serde_json::Value` would round (integers beyond `u64` and integer `-0`)
/// keep Python's exact semantics. Other requests use [`handle`].
pub fn handle_text(input: &str) -> Result<Value, OpsError> {
    match serde_json::from_str::<Value>(input) {
        Ok(value) => {
            if value.as_object().and_then(value_envelope_op) == Some("fingerprint") {
                let raw = parse_py_json(input).map_err(|err| {
                    OpsError::invalid_request(format!("request is not JSON: {}", err.message()))
                })?;
                let object = raw
                    .as_object()
                    .ok_or_else(|| OpsError::invalid_request("request must be an issue object"))?;
                fingerprint_request_value(object)
            } else {
                handle(value)
            }
        }
        Err(err) => {
            match parse_py_json(input) {
                Ok(PyValue::Object(object)) => {
                    if py_envelope_op(&object) == Some("fingerprint") {
                        return fingerprint_request_value(&object);
                    }
                }
                Err(PyJsonError::Unsupported(reason)) => {
                    return Err(OpsError::invalid_request(format!(
                        "request is not JSON: unsupported JSON ({reason})"
                    )));
                }
                _ => {}
            }
            Err(OpsError::invalid_request(format!(
                "request is not JSON: {err}"
            )))
        }
    }
}
