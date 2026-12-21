//! Bounded-work controller contract checks (G9 guardrails).
//!
//! This crate ports the vault's `Scripts/bounded_work_controller_checks.py`:
//! contract normalisation, the JSON-or-Markdown-fence loader, the violation
//! linter and the `--json` payload of its command line. The Python reads the
//! contract from a path; here the request carries the contract object or the
//! document text, so the crate makes no file system, Multica, network or git
//! call and owns no state.
//!
//! Operations (`op`):
//!
//! | `op` | request fields | answer |
//! |---|---|---|
//! | `normalize` | `contract` | `normalize_controller_contract` |
//! | `load` | `text` | `load_controller_contract` on the document text |
//! | `lint` | `contract` | `lint_bounded_work_controller` as a list of violation dicts |
//! | `assert` | `contract` | `null`, or a `failed` error with the summary |
//! | `check` | `text` | the payload `main(["--contract", ..., "--json"])` prints |
//!
//! Exit-code mapping: Python's `ContractFormatError` (shell exit 2) is an
//! `invalid_request` error (`EXIT_INVALID_REQUEST`) on the four lower-level
//! operations, and `BoundedWorkControllerError` (violations, shell exit 1) is a
//! `failed` error (`EXIT_FAILED`) on `assert`. `check` mirrors `main`: it answers
//! with the payload document in both cases, `{"ok": false, "error_code":
//! "contract_format", ...}` included, so the shadow comparison is a plain JSON
//! comparison.
//!
//! Known gap: the text of a JSON syntax error comes from `serde_json`, not from
//! Python's `json.JSONDecodeError`; the parity fixtures do not cover it.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// `CONTRACT_SCHEMA_VERSION`.
pub const CONTRACT_SCHEMA_VERSION: &str = "bounded-work-controller.v1";

/// `TOP_LEVEL_KEYS`.
pub const TOP_LEVEL_KEYS: [&str; 12] = [
    "schema_version",
    "name",
    "input_cap",
    "output_cap",
    "timeout_seconds",
    "max_retries",
    "respect_retry_after",
    "backoff_seconds",
    "cache_key",
    "cache_staleness_seconds",
    "early_stop_reason_field",
    "cleanup_failure_policy",
];

/// `SILENT_CLEANUP_POLICIES`.
pub const SILENT_CLEANUP_POLICIES: [&str; 4] = ["silent", "ignore", "swallow", "none"];

const FENCE_MARKER: &str = "```bounded-work-controller-json";
const FENCE_END: &str = "\n```";

/// `ContractFormatError`: the message Python would carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractFormatError(pub String);

impl ContractFormatError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// `ControllerViolation`. `value` is the offending JSON value, unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct ControllerViolation {
    pub code: &'static str,
    pub subject: &'static str,
    pub detail: &'static str,
    pub value: Value,
}

impl ControllerViolation {
    /// `_violation_dict`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "subject": self.subject,
            "detail": self.detail,
            "value": self.value,
        })
    }
}

/// Python `str.isspace` (what `str.strip`, `lstrip` and regex `\s` use).
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_space)
}

/// An integral JSON number (Python `int`, never `bool`).
fn is_int(value: &Value) -> bool {
    matches!(value, Value::Number(n) if n.is_i64() || n.is_u64())
}

/// A JSON number (Python `int` or `float`).
fn is_number(value: &Value) -> bool {
    value.is_number()
}

fn float_value(value: &Value) -> Value {
    // `float(value)`: integers become floats, so `30` is emitted as `30.0`.
    value
        .as_f64()
        .and_then(Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

/// `_optional_number`.
fn optional_number(value: &Value, field: &str) -> Result<Value, ContractFormatError> {
    match value {
        Value::Null => Ok(Value::Null),
        v if is_number(v) => Ok(float_value(v)),
        _ => Err(ContractFormatError::new(format!(
            "{field} must be a number"
        ))),
    }
}

/// `_optional_int`.
fn optional_int(value: &Value, field: &str) -> Result<Value, ContractFormatError> {
    match value {
        Value::Null => Ok(Value::Null),
        v if is_int(v) => Ok(v.clone()),
        _ => Err(ContractFormatError::new(format!(
            "{field} must be an integer"
        ))),
    }
}

/// `_non_empty_string`.
fn non_empty_string(value: &Value, field: &str) -> Result<Value, ContractFormatError> {
    match value {
        Value::String(text) if !py_strip(text).is_empty() => {
            Ok(Value::String(py_strip(text).to_owned()))
        }
        _ => Err(ContractFormatError::new(format!(
            "{field} must be a non-empty string"
        ))),
    }
}

/// `_normalize_backoff_seconds`.
fn normalize_backoff_seconds(value: &Value) -> Result<Value, ContractFormatError> {
    let items: Vec<&Value> = match value {
        Value::Null => return Ok(Value::Array(Vec::new())),
        // `isinstance(True, int)`: a bool scalar is listed, then refused by index.
        v if is_int(v) || v.is_boolean() => vec![v],
        Value::Array(items) => items.iter().collect(),
        _ => {
            return Err(ContractFormatError::new(
                "backoff_seconds must be an integer or list of integers",
            ))
        }
    };
    let mut normalized = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let non_negative = is_int(item) && item.as_i64().is_none_or(|n| n >= 0);
        if !non_negative {
            return Err(ContractFormatError::new(format!(
                "backoff_seconds[{index}] must be a non-negative integer"
            )));
        }
        normalized.push(item.clone());
    }
    Ok(Value::Array(normalized))
}

/// Python `repr()` of a `str`, as used by `{sorted(unknown)!r}`.
fn py_str_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if py_printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x1_0000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// Approximation of Python `str.isprintable` for one character.
fn py_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() || c.is_whitespace() {
        return false;
    }
    // Format (Cf) and private-use characters that `repr` escapes.
    let code = c as u32;
    let hidden = matches!(
        code,
        0xAD | 0x600..=0x605
            | 0x61C
            | 0x6DD
            | 0x70F
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0xE000..=0xF8FF
            | 0xF0000..=0x10_FFFF
    );
    !hidden
}

fn get<'a>(data: &'a Map<String, Value>, key: &str) -> &'a Value {
    data.get(key).unwrap_or(&Value::Null)
}

/// `normalize_controller_contract`.
pub fn normalize_controller_contract(data: &Value) -> Result<Value, ContractFormatError> {
    let Value::Object(data) = data else {
        return Err(ContractFormatError::new(
            "contract root must be a JSON object",
        ));
    };
    let mut unknown: Vec<&String> = data
        .keys()
        .filter(|key| !TOP_LEVEL_KEYS.contains(&key.as_str()))
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        let listed: Vec<String> = unknown.iter().map(|key| py_str_repr(key)).collect();
        return Err(ContractFormatError::new(format!(
            "contract has unsupported keys: [{}]",
            listed.join(", ")
        )));
    }
    let schema_version = get(data, "schema_version");
    if !schema_version.is_null() && schema_version != &json!(CONTRACT_SCHEMA_VERSION) {
        return Err(ContractFormatError::new(format!(
            "schema_version must be '{CONTRACT_SCHEMA_VERSION}'"
        )));
    }

    let mut out = Map::new();
    out.insert("schema_version".into(), json!(CONTRACT_SCHEMA_VERSION));
    out.insert("name".into(), non_empty_string(get(data, "name"), "name")?);
    out.insert(
        "input_cap".into(),
        optional_int(get(data, "input_cap"), "input_cap")?,
    );
    out.insert(
        "output_cap".into(),
        optional_int(get(data, "output_cap"), "output_cap")?,
    );
    out.insert(
        "timeout_seconds".into(),
        optional_number(get(data, "timeout_seconds"), "timeout_seconds")?,
    );
    out.insert(
        "max_retries".into(),
        optional_int(get(data, "max_retries"), "max_retries")?,
    );
    out.insert(
        "respect_retry_after".into(),
        get(data, "respect_retry_after").clone(),
    );
    out.insert(
        "backoff_seconds".into(),
        normalize_backoff_seconds(get(data, "backoff_seconds"))?,
    );
    out.insert("cache_key".into(), get(data, "cache_key").clone());
    out.insert(
        "cache_staleness_seconds".into(),
        optional_number(
            get(data, "cache_staleness_seconds"),
            "cache_staleness_seconds",
        )?,
    );
    out.insert(
        "early_stop_reason_field".into(),
        get(data, "early_stop_reason_field").clone(),
    );
    out.insert(
        "cleanup_failure_policy".into(),
        get(data, "cleanup_failure_policy").clone(),
    );
    Ok(Value::Object(out))
}

/// The body of the first `bounded-work-controller-json` fence, as
/// `CONTRACT_FENCE_RE.search` finds it: the marker, `\s*\n`, a lazy body, `\n` ```.
fn fence_body(text: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(offset) = text[from..].find(FENCE_MARKER) {
        let after = from + offset + FENCE_MARKER.len();
        let run_len = text[after..]
            .find(|c: char| !py_space(c))
            .unwrap_or(text.len() - after);
        let run = &text[after..after + run_len];
        // `\s*` is greedy and backtracks to a `\n`: try the last newline first.
        let newlines: Vec<usize> = run.match_indices('\n').map(|(i, _)| i).collect();
        for newline in newlines.into_iter().rev() {
            let start = after + newline + 1;
            if let Some(end) = text[start..].find(FENCE_END) {
                return Some(&text[start..start + end]);
            }
        }
        from += offset + 1;
        while !text.is_char_boundary(from) {
            from += 1;
        }
    }
    None
}

/// `load_controller_contract` on the text a path would have held.
pub fn load_controller_contract(text: &str) -> Result<Value, ContractFormatError> {
    let body = if text.trim_start_matches(py_space).starts_with('{') {
        text
    } else {
        fence_body(text).ok_or_else(|| {
            ContractFormatError::new(
                "contract markdown must contain one bounded-work-controller-json fence",
            )
        })?
    };
    let data: Value = serde_json::from_str(body)
        .map_err(|err| ContractFormatError::new(format!("invalid JSON: {err}")))?;
    normalize_controller_contract(&data)
}

fn violation(
    code: &'static str,
    subject: &'static str,
    detail: &'static str,
    value: &Value,
) -> ControllerViolation {
    ControllerViolation {
        code,
        subject,
        detail,
        value: value.clone(),
    }
}

/// `isinstance(value, (int, float))` with a value comparison against zero.
fn positive(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| n > 0.0)
}

fn non_blank_string(value: &Value) -> bool {
    matches!(value, Value::String(text) if !py_strip(text).is_empty())
}

/// `lint_bounded_work_controller`.
pub fn lint_bounded_work_controller(
    contract: &Value,
) -> Result<Vec<ControllerViolation>, ContractFormatError> {
    let normalized = normalize_controller_contract(contract)?;
    let field = |name: &str| normalized.get(name).unwrap_or(&Value::Null);
    let mut violations = Vec::new();

    let input_cap = field("input_cap");
    if !(is_int(input_cap) && positive(input_cap)) {
        violations.push(violation(
            "input_cap_unbounded",
            "input_cap",
            "controller must cap scanned or fetched input items",
            input_cap,
        ));
    }
    let output_cap = field("output_cap");
    if !(is_int(output_cap) && positive(output_cap)) {
        violations.push(violation(
            "output_cap_unbounded",
            "output_cap",
            "controller must cap emitted or persisted output items separately from input",
            output_cap,
        ));
    }
    let timeout_seconds = field("timeout_seconds");
    if !positive(timeout_seconds) {
        violations.push(violation(
            "timeout_missing",
            "timeout_seconds",
            "external I/O and scan loops must declare a positive timeout",
            timeout_seconds,
        ));
    }
    let max_retries = field("max_retries");
    if !(is_int(max_retries) && max_retries.as_f64().is_some_and(|n| n >= 0.0)) {
        violations.push(violation(
            "retry_unbounded",
            "max_retries",
            "retry loops must declare a finite retry ceiling",
            max_retries,
        ));
    }
    let respect_retry_after = field("respect_retry_after");
    if respect_retry_after != &Value::Bool(true) {
        violations.push(violation(
            "retry_after_not_respected",
            "respect_retry_after",
            "controllers must honor Retry-After/backoff signals instead of tight loops",
            respect_retry_after,
        ));
    }
    let backoff = field("backoff_seconds");
    if backoff.as_array().is_none_or(Vec::is_empty) {
        violations.push(violation(
            "backoff_missing",
            "backoff_seconds",
            "retry controllers must declare a backoff schedule",
            backoff,
        ));
    }
    let cache_key = field("cache_key");
    if !non_blank_string(cache_key) {
        violations.push(violation(
            "cache_key_missing",
            "cache_key",
            "cache reuse must declare an explicit cache key",
            cache_key,
        ));
    }
    let cache_staleness = field("cache_staleness_seconds");
    if !positive(cache_staleness) {
        violations.push(violation(
            "cache_staleness_missing",
            "cache_staleness_seconds",
            "cache reuse must declare positive staleness bounds",
            cache_staleness,
        ));
    }
    let early_stop = field("early_stop_reason_field");
    if !non_blank_string(early_stop) {
        violations.push(violation(
            "early_stop_reason_missing",
            "early_stop_reason_field",
            "bounded scans must record why they stopped early",
            early_stop,
        ));
    }
    let cleanup = field("cleanup_failure_policy");
    if !non_blank_string(cleanup) {
        violations.push(violation(
            "cleanup_policy_missing",
            "cleanup_failure_policy",
            "cleanup failure handling must be declared explicitly",
            cleanup,
        ));
    } else if let Value::String(policy) = cleanup {
        if SILENT_CLEANUP_POLICIES.contains(&py_strip(policy).to_lowercase().as_str()) {
            violations.push(violation(
                "cleanup_failure_silent",
                "cleanup_failure_policy",
                "cleanup failures must not be swallowed silently",
                cleanup,
            ));
        }
    }
    Ok(violations)
}

/// `assert_bounded_work_controller`: the error summary, or `None` when valid.
pub fn assert_bounded_work_controller(
    contract: &Value,
) -> Result<Option<String>, ContractFormatError> {
    let violations = lint_bounded_work_controller(contract)?;
    if violations.is_empty() {
        return Ok(None);
    }
    let summary: Vec<String> = violations
        .iter()
        .take(8)
        .map(|v| format!("{}:{}", v.code, v.subject))
        .collect();
    Ok(Some(format!(
        "bounded-work controller contract invalid ({}): {}",
        violations.len(),
        summary.join("; ")
    )))
}

fn payload(violations: &[ControllerViolation]) -> Value {
    json!({
        "ok": violations.is_empty(),
        "violation_count": violations.len(),
        "violations": violations.iter().map(ControllerViolation::to_json).collect::<Vec<_>>(),
    })
}

fn format_error(error: ContractFormatError) -> OpsError {
    OpsError::invalid_request(error.0)
}

fn required<'a>(request: &'a Value, key: &str) -> Result<&'a Value, OpsError> {
    request
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("request.{key} is required")))
}

fn text_of<'a>(request: &'a Value, key: &str) -> Result<&'a str, OpsError> {
    required(request, key)?
        .as_str()
        .ok_or_else(|| OpsError::invalid_request(format!("request.{key} must be a string")))
}

/// Handle one stdio request.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("request.op must be a string"))?;
    match op {
        "normalize" => {
            normalize_controller_contract(required(&request, "contract")?).map_err(format_error)
        }
        "load" => load_controller_contract(text_of(&request, "text")?).map_err(format_error),
        "lint" => {
            let violations = lint_bounded_work_controller(required(&request, "contract")?)
                .map_err(format_error)?;
            Ok(Value::Array(
                violations
                    .iter()
                    .map(ControllerViolation::to_json)
                    .collect(),
            ))
        }
        "assert" => match assert_bounded_work_controller(required(&request, "contract")?)
            .map_err(format_error)?
        {
            None => Ok(Value::Null),
            Some(summary) => Err(OpsError::failed(summary)),
        },
        "check" => {
            let text = text_of(&request, "text")?;
            let checked = load_controller_contract(text)
                .and_then(|contract| lint_bounded_work_controller(&contract));
            Ok(match checked {
                Ok(violations) => payload(&violations),
                Err(error) => json!({
                    "ok": false,
                    "error_code": "contract_format",
                    "error": error.0,
                }),
            })
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_repr_of_keys() {
        assert_eq!(py_str_repr("a"), "'a'");
        assert_eq!(py_str_repr("it's"), "\"it's\"");
        assert_eq!(py_str_repr("a\nb"), "'a\\nb'");
        assert_eq!(py_str_repr("é"), "'é'");
        assert_eq!(py_str_repr("\u{7f}"), "'\\x7f'");
    }

    #[test]
    fn fence_regex_backtracking() {
        let doc = format!("{FENCE_MARKER}\n\n```");
        assert_eq!(fence_body(&doc), Some(""));
        assert_eq!(
            fence_body("x```bounded-work-controller-json\n{}\n```"),
            Some("{}")
        );
        assert_eq!(fence_body("```bounded-work-controller-json {}\n```"), None);
    }
}
