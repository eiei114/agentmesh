//! Port of the decision core of `operator_note_common.py`.
//!
//! The module decides whether an operator note may be posted visibly on an
//! assigned issue without re-triggering its runs, formats the non-triggering
//! comment, and plans the metadata, cancellation and unassign steps. Every
//! external effect (Multica CLI, temp files, process launch, clock) stays out:
//! the caller passes the already-read issue and runs plus an explicit
//! `generated_at`, and a thin wrapper performs the planned writes.

use serde_json::{json, Map, Value};

use agentmesh_ops_kit::OpsError;

/// `OPERATOR_NOTE_KINDS`, in the order the Python frozenset is documented.
pub const OPERATOR_NOTE_KINDS: [&str; 4] = ["stop", "split", "diagnosis", "note"];
/// `NON_TERMINAL_RUN_STATUSES`.
pub const NON_TERMINAL_RUN_STATUSES: [&str; 3] = ["running", "in_progress", "queued"];
/// `OPERATOR_NOTE_VISIBLE_MARKER`.
pub const OPERATOR_NOTE_VISIBLE_MARKER: &str = "Operator note (non-triggering)";
/// `METADATA_PREFIX`.
pub const METADATA_PREFIX: &str = "operator_note";

/// Reason: the issue has no assignee.
pub const REASON_NO_ASSIGNEE: &str = "no_assignee";
/// Reason: the assignee is cleared first.
pub const REASON_UNASSIGN_FIRST: &str = "unassign_first";
/// Reason: a visible comment would re-trigger the assignee.
pub const REASON_RETRIGGER: &str = "assigned_issue_visible_comment_would_retrigger";

/// The exact `RuntimeError` text of a refused visible comment.
pub const REFUSAL_MESSAGE: &str = "visible operator note refused: assigned issues retrigger comment-triggered runs; use metadata-only mode or pass --unassign-first / safe-operator-stop.py";

const CLOSING_SENTENCE: &str = "This is operator evidence only. It is not a work request and must not re-trigger the previous assignee.";

// ---------------------------------------------------------------------------
// Python spellings
// ---------------------------------------------------------------------------

/// Python truthiness of a JSON value.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int != 0
            } else if let Some(int) = number.as_u64() {
                int != 0
            } else {
                number.as_f64().is_some_and(|float| float != 0.0)
            }
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `str.strip()`: Unicode whitespace plus the `\x1c`-`\x1f` separators.
fn py_strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

/// Python `str(value or "")`.
fn py_str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if is_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

/// Python `str(value)`.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => py_number(number),
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python `repr(value)`. Object members follow serde_json's sorted order;
/// Python follows insertion order (see the README's boundaries).
fn py_repr(value: &Value) -> String {
    match value {
        Value::String(text) => py_quote(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, item)| format!("{}: {}", py_quote(key), py_repr(item)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => py_str(other),
    }
}

/// Python `repr(str)`.
fn py_quote(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\'' if quote == '\'' => out.push_str("\\'"),
            ch if (ch as u32) < 0x20 || ('\u{7f}'..='\u{a0}').contains(&ch) => {
                out.push_str(&format!("\\x{:02x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

/// Python `str(number)`.
fn py_number(number: &serde_json::Number) -> String {
    if let Some(int) = number.as_i64() {
        return int.to_string();
    }
    if let Some(int) = number.as_u64() {
        return int.to_string();
    }
    number.as_f64().map_or_else(|| number.to_string(), py_float)
}

/// Python `repr(float)`: shortest round-trip digits, exponent form outside
/// `1e-4 <= |x| < 1e16`.
fn py_float(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let sign = if value < 0.0 { "-" } else { "" };
    if (-4..16).contains(&exponent) {
        if exponent >= 0 {
            let point = usize::try_from(exponent).unwrap_or(0) + 1;
            if digits.len() <= point {
                format!("{sign}{digits}{}.0", "0".repeat(point - digits.len()))
            } else {
                format!("{sign}{}.{}", &digits[..point], &digits[point..])
            }
        } else {
            let zeros = usize::try_from(-exponent - 1).unwrap_or(0);
            format!("{sign}0.{}{digits}", "0".repeat(zeros))
        }
    } else {
        let head = &digits[..1];
        let tail = &digits[1..];
        let exp_sign = if exponent < 0 { '-' } else { '+' };
        let mantissa = if tail.is_empty() {
            head.to_owned()
        } else {
            format!("{head}.{tail}")
        };
        format!("{sign}{mantissa}e{exp_sign}{:02}", exponent.abs())
    }
}

/// Python type name used in `AttributeError`/`TypeError` text.
fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => {
            if number.is_f64() {
                "float"
            } else {
                "int"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

// ---------------------------------------------------------------------------
// Request helpers
// ---------------------------------------------------------------------------

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

fn require_object<'a>(
    request: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    request
        .get(field)
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(format!("{field} must be an object")))
}

fn require_str<'a>(request: &'a Map<String, Value>, field: &str) -> Result<&'a str, OpsError> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{field} must be a string")))
}

fn require_bool(request: &Map<String, Value>, field: &str) -> Result<bool, OpsError> {
    request
        .get(field)
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid(format!("{field} must be a boolean")))
}

/// An optional list of strings; absent or `null` reads as empty.
fn optional_strings(request: &Map<String, Value>, field: &str) -> Result<Vec<String>, OpsError> {
    match request.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid(format!("{field} must be a list of strings")))
            })
            .collect(),
        Some(_) => Err(invalid(format!("{field} must be a list of strings"))),
    }
}

/// `extra_metadata` as ordered `[key, value]` pairs, collapsed the way a Python
/// `dict` built from them would: a repeated key keeps its first position and
/// takes its last value.
fn optional_metadata(
    request: &Map<String, Value>,
    field: &str,
) -> Result<Vec<(String, String)>, OpsError> {
    let message = format!("{field} must be a list of [key, value] string pairs");
    let items = match request.get(field) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(invalid(message)),
    };
    let mut pairs: Vec<(String, String)> = Vec::new();
    for item in items {
        let pair = item
            .as_array()
            .filter(|pair| pair.len() == 2)
            .ok_or_else(|| invalid(message.clone()))?;
        let (Some(key), Some(value)) = (pair[0].as_str(), pair[1].as_str()) else {
            return Err(invalid(message));
        };
        match pairs.iter_mut().find(|(existing, _)| existing == key) {
            Some(slot) => slot.1 = value.to_owned(),
            None => pairs.push((key.to_owned(), value.to_owned())),
        }
    }
    Ok(pairs)
}

// ---------------------------------------------------------------------------
// Pure behaviours
// ---------------------------------------------------------------------------

/// `issue_has_assignee`: `bool(str(issue.get("assignee_id") or "").strip())`.
#[must_use]
pub fn issue_has_assignee(issue: &Map<String, Value>) -> bool {
    !py_strip(&py_str_or_empty(issue.get("assignee_id"))).is_empty()
}

/// `visible_comment_allowed`: `(allowed, reason)`.
#[must_use]
pub fn visible_comment_allowed(
    issue: &Map<String, Value>,
    unassign_first: bool,
) -> (bool, &'static str) {
    if !issue_has_assignee(issue) {
        (true, REASON_NO_ASSIGNEE)
    } else if unassign_first {
        (true, REASON_UNASSIGN_FIRST)
    } else {
        (false, REASON_RETRIGGER)
    }
}

/// `format_operator_note_visible_comment`.
#[must_use]
pub fn format_operator_note_visible_comment(
    kind: &str,
    body: &str,
    source: &str,
    generated_at: &str,
    extra_lines: &[String],
) -> String {
    let mut lines = vec![
        format!("{OPERATOR_NOTE_VISIBLE_MARKER}: `{kind}`"),
        String::new(),
        py_strip(body).to_owned(),
        String::new(),
        format!("- source: `{source}`"),
        format!("- recorded_at: `{generated_at}`"),
    ];
    lines.extend(extra_lines.iter().cloned());
    lines.push(String::new());
    lines.push(CLOSING_SENTENCE.to_owned());
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// `record_operator_note_metadata`: the ordered `(key, value)` plan.
#[must_use]
pub fn record_operator_note_metadata(
    kind: &str,
    body: &str,
    source: &str,
    generated_at: &str,
    extra_metadata: &[(String, String)],
) -> Vec<(String, String)> {
    let mut plan = vec![
        (
            format!("{METADATA_PREFIX}_last_at"),
            generated_at.to_owned(),
        ),
        (format!("{METADATA_PREFIX}_kind"), kind.to_owned()),
        (format!("{METADATA_PREFIX}_body"), body.to_owned()),
        (format!("{METADATA_PREFIX}_source"), source.to_owned()),
    ];
    plan.extend(extra_metadata.iter().cloned());
    plan
}

/// The selection part of `cancel_non_terminal_runs`.
///
/// Mirrors `runs = run_json(...) or []` followed by
/// `for run in runs: (run or {}).get(...)`, including the exceptions Python
/// raises for malformed entries (reported as `failed` with Python's text).
pub fn select_cancellable_runs(runs: &Value) -> Result<Vec<String>, OpsError> {
    let entries: Vec<&Value> = if !is_truthy(runs) {
        Vec::new()
    } else {
        match runs {
            Value::Array(items) => items.iter().collect(),
            // Iterating a string yields characters and a mapping yields keys,
            // both of which are strings without `.get`.
            Value::String(_) | Value::Object(_) => {
                return Err(OpsError::failed("'str' object has no attribute 'get'"))
            }
            other => {
                return Err(OpsError::failed(format!(
                    "'{}' object is not iterable",
                    py_type_name(other)
                )))
            }
        }
    };
    let mut selected = Vec::new();
    for run in entries {
        let object = if is_truthy(run) {
            match run.as_object() {
                Some(object) => object,
                None => {
                    return Err(OpsError::failed(format!(
                        "'{}' object has no attribute 'get'",
                        py_type_name(run)
                    )))
                }
            }
        } else {
            continue;
        };
        let run_id = py_str_or_empty(object.get("id"));
        let status = py_str_or_empty(object.get("status")).to_lowercase();
        if !run_id.is_empty() && NON_TERMINAL_RUN_STATUSES.contains(&status.as_str()) {
            selected.push(run_id);
        }
    }
    Ok(selected)
}

/// One planned write, in the order Python performs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `multica issue cancel-task <run_id> --issue <issue_id>`.
    CancelTask { run_id: String, issue_id: String },
    /// `multica issue assign <issue_key> --unassign`.
    Unassign { issue_key: String },
    /// `multica issue metadata set <issue_key> --key --value --type string`.
    MetadataSet {
        issue_key: String,
        key: String,
        value: String,
    },
    /// `multica issue comment add <issue_key>` with this body.
    CommentAdd { issue_key: String, body: String },
}

impl Step {
    fn to_json(&self) -> Value {
        match self {
            Self::CancelTask { run_id, issue_id } => {
                json!({ "step": "cancel_task", "run_id": run_id, "issue_id": issue_id })
            }
            Self::Unassign { issue_key } => json!({ "step": "unassign", "issue_key": issue_key }),
            Self::MetadataSet {
                issue_key,
                key,
                value,
            } => json!({
                "step": "metadata_set",
                "issue_key": issue_key,
                "key": key,
                "value": value,
            }),
            Self::CommentAdd { issue_key, body } => {
                json!({ "step": "comment_add", "issue_key": issue_key, "body": body })
            }
        }
    }
}

/// The result of `apply_operator_note` plus the writes that produce it.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The dict `apply_operator_note` returns.
    pub result: Value,
    /// The writes, in Python's order.
    pub steps: Vec<Step>,
}

/// Inputs of `apply_operator_note` that the caller already read.
#[derive(Debug, Clone)]
pub struct ApplyInputs<'a> {
    /// The issue record.
    pub issue: &'a Map<String, Value>,
    /// Note kind.
    pub kind: &'a str,
    /// Note body.
    pub body: &'a str,
    /// Note source.
    pub source: &'a str,
    /// Whether a visible comment is requested.
    pub visible_comment: bool,
    /// Whether to unassign first.
    pub unassign_first: bool,
    /// What `multica issue runs` returned.
    pub runs: &'a Value,
    /// The timestamp Python reads from the clock.
    pub generated_at: &'a str,
    /// `extra_metadata`, ordered.
    pub extra_metadata: &'a [(String, String)],
    /// `extra_visible_lines`.
    pub extra_visible_lines: &'a [String],
}

/// The decision part of `apply_operator_note`.
pub fn plan_operator_note(inputs: &ApplyInputs<'_>) -> Result<Plan, OpsError> {
    if !OPERATOR_NOTE_KINDS.contains(&inputs.kind) {
        return Err(OpsError::failed(format!(
            "unsupported operator note kind: {}",
            inputs.kind
        )));
    }
    let issue = inputs.issue;
    let issue_key = {
        let identifier = py_str_or_empty(issue.get("identifier"));
        if identifier.is_empty() {
            py_str_or_empty(issue.get("id"))
        } else {
            identifier
        }
    };
    let issue_id = {
        let id = py_str_or_empty(issue.get("id"));
        if id.is_empty() {
            issue_key.clone()
        } else {
            id
        }
    };
    let previous_assignee = py_str_or_empty(issue.get("assignee_id"));

    let (allowed, visibility_reason) = visible_comment_allowed(issue, inputs.unassign_first);
    if inputs.visible_comment && !allowed {
        return Err(OpsError::failed(REFUSAL_MESSAGE));
    }

    let mut steps = Vec::new();
    let mut cancelled_runs = Vec::new();
    let mut assignee_cleared = false;
    if inputs.unassign_first && !previous_assignee.is_empty() {
        cancelled_runs = select_cancellable_runs(inputs.runs)?;
        for run_id in &cancelled_runs {
            steps.push(Step::CancelTask {
                run_id: run_id.clone(),
                issue_id: issue_id.clone(),
            });
        }
        steps.push(Step::Unassign {
            issue_key: issue_key.clone(),
        });
        assignee_cleared = true;
    }

    let mut metadata_payload = inputs.extra_metadata.to_vec();
    if !previous_assignee.is_empty()
        && !metadata_payload
            .iter()
            .any(|(key, _)| key == "operator_note_previous_assignee")
    {
        metadata_payload.push((
            "operator_note_previous_assignee".to_owned(),
            previous_assignee,
        ));
    }
    for (key, value) in record_operator_note_metadata(
        inputs.kind,
        inputs.body,
        inputs.source,
        inputs.generated_at,
        &metadata_payload,
    ) {
        steps.push(Step::MetadataSet {
            issue_key: issue_key.clone(),
            key,
            value,
        });
    }

    if inputs.visible_comment {
        steps.push(Step::CommentAdd {
            issue_key: issue_key.clone(),
            body: format_operator_note_visible_comment(
                inputs.kind,
                inputs.body,
                inputs.source,
                inputs.generated_at,
                inputs.extra_visible_lines,
            ),
        });
    }

    let result = json!({
        "issue_key": issue_key,
        "kind": inputs.kind,
        "recorded_at": inputs.generated_at,
        "visibility_reason": visibility_reason,
        "visible_comment": inputs.visible_comment,
        "assignee_cleared": assignee_cleared,
        "cancelled_runs": cancelled_runs,
        "metadata_only": !inputs.visible_comment,
    });
    Ok(Plan { result, steps })
}

// ---------------------------------------------------------------------------
// Stdio handler
// ---------------------------------------------------------------------------

const MALFORMED: &str = "request must be a JSON object with an op string";

/// Handle one stdio request.
///
/// | `op` | Request fields | Result |
/// | --- | --- | --- |
/// | `issue_has_assignee` | `issue` | `{"has_assignee"}` |
/// | `visible_comment_allowed` | `issue`, `unassign_first` | `{"allowed","reason"}` |
/// | `format_operator_note_visible_comment` | `kind`, `body`, `source`, `generated_at`, `extra_lines?` | `{"comment"}` |
/// | `record_operator_note_metadata` | `kind`, `body`, `source`, `generated_at`, `extra_metadata?` | `{"metadata": [[key, value], ...]}` |
/// | `cancel_non_terminal_runs` | `runs` | `{"cancelled_runs"}` |
/// | `apply_operator_note` | see below | the dict Python returns |
/// | `plan_operator_note` | see below | `{"result", "steps"}` |
///
/// The two apply ops take `issue`, `kind`, `body`, `source`, `visible_comment`,
/// `unassign_first`, `runs`, `generated_at`, `extra_metadata?` and
/// `extra_visible_lines?`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request.as_object().ok_or_else(|| invalid(MALFORMED))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("op must be a string"))?;
    match op {
        "issue_has_assignee" => {
            let issue = require_object(object, "issue")?;
            Ok(json!({ "has_assignee": issue_has_assignee(issue) }))
        }
        "visible_comment_allowed" => {
            let issue = require_object(object, "issue")?;
            let unassign_first = require_bool(object, "unassign_first")?;
            let (allowed, reason) = visible_comment_allowed(issue, unassign_first);
            Ok(json!({ "allowed": allowed, "reason": reason }))
        }
        "format_operator_note_visible_comment" => {
            let comment = format_operator_note_visible_comment(
                require_str(object, "kind")?,
                require_str(object, "body")?,
                require_str(object, "source")?,
                require_str(object, "generated_at")?,
                &optional_strings(object, "extra_lines")?,
            );
            Ok(json!({ "comment": comment }))
        }
        "record_operator_note_metadata" => {
            let plan = record_operator_note_metadata(
                require_str(object, "kind")?,
                require_str(object, "body")?,
                require_str(object, "source")?,
                require_str(object, "generated_at")?,
                &optional_metadata(object, "extra_metadata")?,
            );
            Ok(
                json!({ "metadata": plan.iter().map(|(key, value)| json!([key, value])).collect::<Vec<_>>() }),
            )
        }
        "cancel_non_terminal_runs" => {
            let runs = object.get("runs").unwrap_or(&Value::Null);
            Ok(json!({ "cancelled_runs": select_cancellable_runs(runs)? }))
        }
        "apply_operator_note" | "plan_operator_note" => {
            let extra_metadata = optional_metadata(object, "extra_metadata")?;
            let extra_visible_lines = optional_strings(object, "extra_visible_lines")?;
            let plan = plan_operator_note(&ApplyInputs {
                issue: require_object(object, "issue")?,
                kind: require_str(object, "kind")?,
                body: require_str(object, "body")?,
                source: require_str(object, "source")?,
                visible_comment: require_bool(object, "visible_comment")?,
                unassign_first: require_bool(object, "unassign_first")?,
                runs: object.get("runs").unwrap_or(&Value::Null),
                generated_at: require_str(object, "generated_at")?,
                extra_metadata: &extra_metadata,
                extra_visible_lines: &extra_visible_lines,
            })?;
            if op == "apply_operator_note" {
                Ok(plan.result)
            } else {
                Ok(json!({
                    "result": plan.result,
                    "steps": plan.steps.iter().map(Step::to_json).collect::<Vec<_>>(),
                }))
            }
        }
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py_float_matches_python_repr() {
        assert_eq!(py_float(1.0), "1.0");
        assert_eq!(py_float(1.5), "1.5");
        assert_eq!(py_float(0.0001), "0.0001");
        assert_eq!(py_float(0.00001), "1e-05");
        assert_eq!(py_float(1e16), "1e+16");
        assert_eq!(py_float(123_456.789), "123456.789");
        assert_eq!(py_float(-2.5e20), "-2.5e+20");
    }

    #[test]
    fn strip_matches_python_whitespace() {
        assert_eq!(py_strip("\u{1c} a \u{a0}\n"), "a");
    }
}
