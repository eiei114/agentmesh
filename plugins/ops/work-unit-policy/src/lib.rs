//! Micro Work Unit admission and compact terminal telemetry (unstable).
//!
//! This crate ports `work_unit_policy.py`: `IMPLEMENTATION_KINDS`, the four
//! English and four Japanese pattern sets, `_issue_text_for_classification`,
//! `evaluate_work_unit_admission`, `_parse_terminal_value` and
//! `normalize_work_unit_terminal`. Decision fields, category order, the fixed
//! `suggested_slices` order, the terminal projection and every value a Python
//! payload produces match the module. Python remains authoritative until a
//! separate owner decision switches a controller.
//!
//! The crate is pure. It calls no Multica command, opens no file, writes no
//! ledger and reaches no network: a request carries the issue record and, for
//! the terminal operation, the run payload the vault wrapper already loaded.
//!
//! Two things the port keeps that are easy to lose:
//!
//! - body classification strips the leading YAML frontmatter block and the
//!   `<!-- review-lessons:start -->` hint block, because the controller writes
//!   both itself; keeping either would let a controller-generated block decide
//!   admission (measured 2026-11-04/05 as false positives);
//! - the Japanese pattern sets match the title only, while the English sets
//!   match title plus body. Japanese body text is dominated by out-of-scope
//!   declarations and citations, so body matching over-blocks.

use std::sync::LazyLock;

use agentmesh_ops_kit::OpsError;
use regex::Regex;
use serde_json::{json, Map, Value};

/// `IMPLEMENTATION_KINDS`: `metadata.task_kind` values that mean implementation.
const IMPLEMENTATION_KINDS: [&str; 6] = [
    "implementation",
    "pr_delivery",
    "review_fix",
    "bugfix",
    "ci_fix",
    "toolchain_repair",
];

/// `BROAD_QA_PATTERNS`, in module order.
const BROAD_QA_PATTERNS: [&str; 6] = [
    r"\bbroad qa\b",
    r"\bfull (?:device |route |regression )?matrix\b",
    r"\bmulti[- ](?:device|environment|platform)\b",
    r"\ball (?:devices|platforms|routes)\b",
    r"\bscreenshot campaign\b",
    r"\bregression batch(?:es)?\b",
];

/// `EVIDENCE_DOC_PATTERNS`, in module order.
const EVIDENCE_DOC_PATTERNS: [&str; 6] = [
    r"\bevidence aggregation\b",
    r"\bledger (?:aggregation|update)\b",
    r"\breport update\b",
    r"\bdocs? update\b",
    r"\bdocumentation update\b",
    r"\bclosure report\b",
];

/// `RESEARCH_PATTERNS`, in module order.
const RESEARCH_PATTERNS: [&str; 3] = [
    r"\bresearch\b",
    r"\binvestigat(?:e|ion)\b",
    r"\bmarket scan\b",
];

/// `IMPLEMENTATION_PATTERNS`, in module order.
const IMPLEMENTATION_PATTERNS: [&str; 4] = [
    r"\bimplement(?:ation)?\b",
    r"\bpatch\b",
    r"\bcode change\b",
    r"\bfix (?:the |a )?(?:bug|failure|issue)\b",
];

/// `BROAD_QA_PATTERNS_JA`, in module order. Title only.
const BROAD_QA_PATTERNS_JA: [&str; 5] = [
    r"総合\s*QA",
    r"全(?:デバイス|プラットフォーム|ルート|端末)",
    r"回帰テスト一式",
    r"総当たり",
    r"全件(?:テスト|検証)",
];

/// `EVIDENCE_DOC_PATTERNS_JA`, in module order. Title only.
const EVIDENCE_DOC_PATTERNS_JA: [&str; 5] = [
    r"台帳(?:更新|を更新|をまとめ)",
    r"証跡(?:集約|をまとめ|レポート)",
    r"レポート(?:更新|作成)",
    r"ドキュメント(?:更新|整備)",
    r"クローズ報告",
];

/// `RESEARCH_PATTERNS_JA`, in module order. Title only.
const RESEARCH_PATTERNS_JA: [&str; 3] = [r"調査", r"原因究明", r"リサーチ"];

/// `IMPLEMENTATION_PATTERNS_JA`, in module order. Title only.
const IMPLEMENTATION_PATTERNS_JA: [&str; 3] = [r"実装", r"修正", r"パッチ"];

/// `TERMINAL_MARKERS`, in module (insertion) order.
const TERMINAL_MARKERS: [(&str, &str); 2] = [
    ("TASK_SPLIT_REQUIRED_JSON", "split_required"),
    ("TASK_STALLED_JSON", "stalled"),
];

/// `ALLOWED_WORK_UNIT_KINDS`.
const ALLOWED_WORK_UNIT_KINDS: [&str; 8] = [
    "reproduce",
    "patch",
    "focused_qa",
    "regression_batch",
    "aggregate",
    "docs",
    "ops",
    "research",
];

/// Payload keys the terminal op probes, in module order.
const TERMINAL_KEYS: [&str; 4] = [
    "work_unit_terminal",
    "terminal_result",
    "task_split_required",
    "task_stalled",
];

/// Payload keys that keep the terminal op going with no structured terminal.
const COUNT_HINT_KEYS: [&str; 5] = [
    "work_unit_kind",
    "work_unit_override",
    "run_duration_seconds",
    "duration_seconds",
    "message_count",
];

/// The `suggested_slices` order, paired with the category that produces it.
const SLICE_ORDER: [(&str, &str); 5] = [
    ("research", "research"),
    ("implementation", "implementation"),
    ("focused_qa", "broad_qa"),
    ("regression_batch", "broad_qa"),
    ("aggregate_docs", "evidence_docs"),
];

/// `_issue_text_for_classification`'s generated-block pattern.
const REVIEW_LESSONS_BLOCK_PATTERN: &str =
    r"<!--\s*review-lessons:start\s*-->[\s\S]*?<!--\s*review-lessons:end\s*-->";

/// `measure`: `len(text) > 16_384` in Python counts code points.
const TERMINAL_TEXT_LIMIT: usize = 16_384;

/// Python's `[:80]` slice on `stall_reason_code`, in code points.
const STALL_REASON_LIMIT: usize = 80;

/// Message for a request the port cannot interpret, as in the other ports.
const MALFORMED: &str = "malformed input value";

static IMPLEMENTATION: LazyLock<Patterns> =
    LazyLock::new(|| Patterns::new(&IMPLEMENTATION_PATTERNS));
static IMPLEMENTATION_JA: LazyLock<Patterns> =
    LazyLock::new(|| Patterns::new(&IMPLEMENTATION_PATTERNS_JA));
static BROAD_QA: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(&BROAD_QA_PATTERNS));
static BROAD_QA_JA: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(&BROAD_QA_PATTERNS_JA));
static EVIDENCE_DOC: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(&EVIDENCE_DOC_PATTERNS));
static EVIDENCE_DOC_JA: LazyLock<Patterns> =
    LazyLock::new(|| Patterns::new(&EVIDENCE_DOC_PATTERNS_JA));
static RESEARCH: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(&RESEARCH_PATTERNS));
static RESEARCH_JA: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(&RESEARCH_PATTERNS_JA));
static REVIEW_LESSONS_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(REVIEW_LESSONS_BLOCK_PATTERN).expect("bundled generated-block pattern compiles")
});

/// A Python pattern tuple compiled once with `re.IGNORECASE`'s `(?i)` form.
struct Patterns(Vec<Regex>);

impl Patterns {
    fn new(sources: &[&str]) -> Self {
        Self(
            sources
                .iter()
                .map(|source| {
                    Regex::new(&format!("(?i){source}"))
                        .expect("bundled work-unit pattern compiles")
                })
                .collect(),
        )
    }

    /// `any(re.search(pattern, text) for pattern in patterns)`.
    fn is_match(&self, text: &str) -> bool {
        self.0.iter().any(|regex| regex.is_match(text))
    }
}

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
        "evaluate_work_unit_admission" => {
            let issue = object
                .get("issue")
                .filter(|value| value.is_object())
                .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
            Ok(evaluate_work_unit_admission(issue))
        }
        "normalize_work_unit_terminal" => {
            let payload = object
                .get("payload")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("payload must be an object"))?;
            Ok(normalize_work_unit_terminal(payload))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

/// `evaluate_work_unit_admission(issue)`.
///
/// `issue` must be an object; the handler enforces that. The result carries
/// `allowed`, `reason`, `categories` (detection order), `work_unit_override`,
/// `work_unit_override_reason_present` and `suggested_slices` (fixed order).
pub fn evaluate_work_unit_admission(issue: &Value) -> Value {
    let no_metadata = Map::new();
    let metadata = issue
        .get("metadata")
        .and_then(Value::as_object)
        .unwrap_or(&no_metadata);
    let text = issue_text_for_classification(issue);
    let title = py_text_or_empty(issue.get("title"));
    let task_kind = py_strip(&py_text_or_empty(metadata.get("task_kind"))).to_lowercase();

    let mut categories: Vec<&str> = Vec::new();
    if IMPLEMENTATION_KINDS.contains(&task_kind.as_str())
        || IMPLEMENTATION.is_match(&text)
        || IMPLEMENTATION_JA.is_match(&title)
    {
        categories.push("implementation");
    }
    if BROAD_QA.is_match(&text) || BROAD_QA_JA.is_match(&title) {
        categories.push("broad_qa");
    }
    if EVIDENCE_DOC.is_match(&text) || EVIDENCE_DOC_JA.is_match(&title) {
        categories.push("evidence_docs");
    }
    if RESEARCH.is_match(&text) || RESEARCH_JA.is_match(&title) {
        categories.push("research");
    }

    let mixed_with_implementation = categories.contains(&"implementation")
        && categories
            .iter()
            .any(|category| matches!(*category, "broad_qa" | "evidence_docs" | "research"));
    let override_flag = metadata.get("work_unit_override") == Some(&Value::Bool(true));
    let override_reason =
        py_strip(&py_text_or_empty(metadata.get("work_unit_override_reason"))).to_owned();
    let (allowed, reason) = if override_flag && override_reason.is_empty() {
        (false, "work_unit_override_reason_missing")
    } else if mixed_with_implementation && !override_flag {
        (false, "mixed_work_unit_scope")
    } else if override_flag {
        (true, "override")
    } else {
        (true, "single_work_unit")
    };

    let suggested_slices: Vec<&str> = SLICE_ORDER
        .iter()
        .filter(|(_, category)| categories.contains(category))
        .map(|(slice, _)| *slice)
        .collect();

    json!({
        "allowed": allowed,
        "reason": reason,
        "categories": categories,
        "work_unit_override": override_flag,
        "work_unit_override_reason_present": !override_reason.is_empty(),
        "suggested_slices": suggested_slices,
    })
}

/// `normalize_work_unit_terminal(payload)`.
///
/// `payload` must be an object. Only allowlisted terminal fields survive, and
/// `None` / empty values are dropped exactly as the module's projection does.
pub fn normalize_work_unit_terminal(payload: &Map<String, Value>) -> Value {
    let mut terminal: Option<Map<String, Value>> = None;
    let mut marker_hint: Option<&'static str> = None;
    for key in TERMINAL_KEYS {
        let Some(value) = payload.get(key) else {
            continue;
        };
        if let Some(parsed) = parse_terminal_value(value) {
            terminal = Some(parsed);
            marker_hint = Some(key);
            break;
        }
    }
    let no_terminal = Map::new();
    let terminal = terminal.as_ref().unwrap_or(&no_terminal);
    if terminal.is_empty()
        && marker_hint.is_none()
        && !COUNT_HINT_KEYS.iter().any(|key| payload.contains_key(*key))
    {
        return json!({});
    }

    let chosen = terminal
        .get("signal")
        .filter(|value| py_truthy(value))
        .or_else(|| terminal.get("type").filter(|value| py_truthy(value)))
        .or_else(|| terminal.get("event").filter(|value| py_truthy(value)));
    let raw_signal = match chosen {
        Some(value) => py_text(value),
        None => marker_hint.unwrap_or("").to_owned(),
    }
    .to_uppercase();

    let mut signal: Option<&str> = None;
    for (marker, normalized) in TERMINAL_MARKERS {
        if raw_signal.contains(marker) || raw_signal.contains(&normalized.to_uppercase()) {
            signal = Some(normalized);
            break;
        }
    }
    if signal.is_none() && matches!(raw_signal.as_str(), "COMPLETED" | "COMPLETE" | "SUCCESS") {
        signal = Some("completed");
    }

    let work_unit_kind = match terminal
        .get("work_unit_kind")
        .filter(|value| py_truthy(value))
        .or_else(|| {
            payload
                .get("work_unit_kind")
                .filter(|value| py_truthy(value))
        }) {
        Some(value) => py_strip(&py_text(value)).to_owned(),
        None => String::new(),
    };
    let work_unit_kind = if ALLOWED_WORK_UNIT_KINDS.contains(&work_unit_kind.as_str()) {
        work_unit_kind
    } else {
        String::new()
    };

    let slices = terminal
        .get("ordered_slices")
        .filter(|value| py_truthy(value))
        .or_else(|| {
            terminal
                .get("suggested_slices")
                .filter(|value| py_truthy(value))
        });
    let split_slice_count = match slices {
        Some(Value::Array(items)) => Some(items.len() as i64),
        Some(_) => terminal_integer(terminal, payload, &["split_slice_count"]),
        None => Some(0),
    };

    let work_unit_override = match terminal
        .get("work_unit_override")
        .or_else(|| payload.get("work_unit_override"))
    {
        Some(value) => py_truthy(value),
        None => false,
    };

    let stall_reason_code = {
        let raw = match terminal
            .get("reason_code")
            .filter(|value| py_truthy(value))
            .or_else(|| {
                terminal
                    .get("stall_reason_code")
                    .filter(|value| py_truthy(value))
            }) {
            Some(value) => py_text(value),
            None => String::new(),
        };
        let truncated: String = py_strip(&raw).chars().take(STALL_REASON_LIMIT).collect();
        if truncated.is_empty() {
            None
        } else {
            Some(truncated)
        }
    };

    let mut result = Map::new();
    if let Some(signal) = signal {
        result.insert("work_unit_terminal_signal".to_owned(), json!(signal));
    }
    if !work_unit_kind.is_empty() {
        result.insert("work_unit_kind".to_owned(), json!(work_unit_kind));
    }
    result.insert("work_unit_override".to_owned(), json!(work_unit_override));
    let counts = [
        (
            "run_duration_seconds",
            terminal_integer(
                terminal,
                payload,
                &["run_duration_seconds", "duration_seconds"],
            ),
        ),
        (
            "message_count",
            terminal_integer(terminal, payload, &["message_count"]),
        ),
        (
            "productive_event_count",
            terminal_integer(terminal, payload, &["productive_event_count"]),
        ),
        (
            "nonproductive_cycle_count",
            terminal_integer(terminal, payload, &["nonproductive_cycle_count"]),
        ),
        (
            "hypothesis_attempt_count",
            terminal_integer(terminal, payload, &["hypothesis_attempt_count"]),
        ),
        ("split_slice_count", split_slice_count),
    ];
    for (key, value) in counts {
        if let Some(value) = value {
            result.insert(key.to_owned(), json!(value));
        }
    }
    if let Some(code) = stall_reason_code {
        result.insert("stall_reason_code".to_owned(), json!(code));
    }
    Value::Object(result)
}

/// `_issue_text_for_classification(issue)`.
fn issue_text_for_classification(issue: &Value) -> String {
    let title = py_text_or_empty(issue.get("title"));
    let mut description = py_text_or_empty(issue.get("description"));
    if let Some(rest) = description.strip_prefix("---") {
        if let Some(offset) = rest.find("\n---") {
            description = rest[offset + 4..].trim_start_matches('\n').to_owned();
        }
    }
    let description = REVIEW_LESSONS_BLOCK.replace_all(&description, "");
    format!("{title}\n{description}")
}

/// `_parse_terminal_value(value)`.
fn parse_terminal_value(value: &Value) -> Option<Map<String, Value>> {
    if let Some(object) = value.as_object() {
        return Some(object.clone());
    }
    let mut text = py_strip(value.as_str()?);
    if text.chars().count() > TERMINAL_TEXT_LIMIT {
        return None;
    }
    for (marker, _) in TERMINAL_MARKERS {
        if let Some(rest) = text.strip_prefix(&format!("{marker}:")) {
            text = py_strip(rest);
            break;
        }
    }
    serde_json::from_str::<Value>(text)
        .ok()?
        .as_object()
        .cloned()
}

/// `integer(*keys)` from `normalize_work_unit_terminal`.
///
/// The value comes from `terminal` first and falls back to `payload` only when
/// the key is absent there, matching `dict.get(key, payload.get(key))`. A
/// `None` value, or one `int()` rejects, moves on to the next key. The result
/// is clamped at zero. Python's unbounded integers saturate at `i64::MAX`.
fn terminal_integer(
    terminal: &Map<String, Value>,
    payload: &Map<String, Value>,
    keys: &[&str],
) -> Option<i64> {
    keys.iter().find_map(|key| {
        let value = terminal.get(*key).or_else(|| payload.get(*key))?;
        if value.is_null() {
            return None;
        }
        py_int(value).map(|number| number.clamp(0, i128::from(i64::MAX)) as i64)
    })
}

/// `PyUnicode_IsSpace`-true characters, the set `str.strip()` removes.
///
/// Python's default `strip()` also removes `\x1c`-`\x1f`, which Rust's
/// `char::is_whitespace` does not.
fn py_is_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
}

/// `text.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

/// Python truthiness of a JSON value.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => !object.is_empty(),
    }
}

/// `str(value or "")`.
fn py_text_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if py_truthy(value) => py_text(value),
        _ => String::new(),
    }
}

/// `str(value)`.
fn py_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// `repr(value)`, best effort for a container or a float.
fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => py_number_text(number),
        Value::String(text) => py_string_repr(text),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(object) => {
            let entries: Vec<String> = object
                .iter()
                .map(|(key, value)| format!("{}: {}", py_string_repr(key), py_repr(value)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}

/// `repr()` of a JSON number: exact for integers, best effort for floats.
fn py_number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    match number.as_f64() {
        Some(value) if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e16 => {
            format!("{value:.1}")
        }
        Some(value) => value.to_string(),
        None => number.to_string(),
    }
}

/// `repr()` of a string with Python's quote choice.
fn py_string_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// `int(value)` for the shapes a terminal payload carries.
///
/// Booleans, integers, floats truncated toward zero and base-10 strings with
/// optional surrounding whitespace, a sign and single inner underscores behave
/// as in Python. A float outside `i64` saturates and non-ASCII digits are
/// rejected; neither appears in a controller payload.
fn py_int(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(flag) => Some(i128::from(*flag)),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Some(i128::from(value))
            } else if let Some(value) = number.as_u64() {
                Some(i128::from(value))
            } else {
                number
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| value.trunc() as i128)
            }
        }
        Value::String(text) => py_int_text(text),
        _ => None,
    }
}

/// `int(text)` in base 10.
fn py_int_text(text: &str) -> Option<i128> {
    let trimmed = py_strip(text);
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut saw_digit = false;
    let mut previous_was_digit = false;
    for character in digits.chars() {
        if character == '_' {
            if !previous_was_digit {
                return None;
            }
            previous_was_digit = false;
            continue;
        }
        let digit = character.to_digit(10)?;
        value = value.checked_mul(10)?.checked_add(i128::from(digit))?;
        saw_digit = true;
        previous_was_digit = true;
    }
    if !saw_digit || !previous_was_digit {
        return None;
    }
    Some(if negative { -value } else { value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn japanese_patterns_never_read_the_body() {
        let issue = json!({
            "title": "設定の置き場所を修正する",
            "description": "調査と台帳更新は別 issue",
            "metadata": { "task_kind": "implementation" },
        });
        assert_eq!(
            evaluate_work_unit_admission(&issue)["categories"],
            json!(["implementation"])
        );
    }

    #[test]
    fn integer_text_follows_python() {
        assert_eq!(py_int_text(" 42 "), Some(42));
        assert_eq!(py_int_text("+42"), Some(42));
        assert_eq!(py_int_text("-7"), Some(-7));
        assert_eq!(py_int_text("1_0"), Some(10));
        assert_eq!(py_int_text("_1"), None);
        assert_eq!(py_int_text("1_"), None);
        assert_eq!(py_int_text("1__0"), None);
        assert_eq!(py_int_text("4.7"), None);
        assert_eq!(py_int_text(""), None);
    }
}
