//! Offline metadata helpers ported from `autopilot_common.py`.

use std::borrow::Cow;

use agentmesh_ops_kit::OpsError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const METADATA_KEY_LIMIT: isize = 50;

fn strip(text: &str) -> &str {
    // Python's str.strip also recognizes the ASCII information separators.
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

fn is_json_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

// Python decodes the integer token -0 as integer 0; serde_json decodes it as a float.
// Replace just the sign with JSON whitespace so token boundaries stay intact. Leave
// string contents, fractional/exponent forms, and malformed numbers to the parser.
fn normalize_integer_negative_zero(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut normalized = None;
    let mut quoted = false;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if byte == b'"' {
            quoted = true;
        } else if byte == b'-'
            && bytes.get(index + 1) == Some(&b'0')
            && (index == 0
                || matches!(bytes[index - 1], b'[' | b':' | b',')
                || is_json_space(bytes[index - 1]))
            && bytes
                .get(index + 2)
                .is_none_or(|&next| matches!(next, b']' | b'}' | b',') || is_json_space(next))
        {
            normalized
                .get_or_insert_with(|| text.to_owned())
                .replace_range(index..index + 1, " ");
        }
    }
    normalized.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Decode one layer of packed metadata. Keep nonblank plain and malformed strings as-is.
/// Packed JSON with more than 127 nested arrays/objects also falls back to the original
/// string, preserving serde_json's recursion limit even when Python would decode it.
pub fn parse_metadata_value(value: Value) -> Value {
    let Value::String(text) = &value else {
        return value;
    };
    let trimmed = strip(text);
    match trimmed {
        "" => Value::String(String::new()),
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ if trimmed.starts_with(['[', '{'])
            || (trimmed.starts_with('"') && trimmed.ends_with('"')) =>
        {
            serde_json::from_str(&normalize_integer_negative_zero(trimmed)).unwrap_or(value)
        }
        _ => value,
    }
}

/// Read from one object-valued `issue` wrapper if present; do not recursively unwrap.
pub fn metadata(issue: &Map<String, Value>, key: &str, default: Value) -> Value {
    let issue = issue
        .get("issue")
        .and_then(Value::as_object)
        .unwrap_or(issue);
    match issue.get("metadata") {
        Some(Value::Object(values)) => {
            parse_metadata_value(values.get(key).cloned().unwrap_or(default))
        }
        Some(packed @ Value::String(_)) => match parse_metadata_value(packed.clone()) {
            Value::Object(mut values) => {
                parse_metadata_value(values.remove(key).unwrap_or(default))
            }
            _ => default,
        },
        _ => default,
    }
}

/// Normalize a value to a list without trying to decode JSON strings.
pub fn as_list(value: Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items,
        Value::String(text) => match strip(&text) {
            "" | "[]" => Vec::new(),
            trimmed => vec![Value::String(trimmed.to_owned())],
        },
        _ => vec![value],
    }
}

/// Borrow the raw top-level dictionary, or an empty dictionary if absent or packed.
pub fn issue_metadata_map(issue: &Map<String, Value>) -> &Map<String, Value> {
    static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    issue
        .get("metadata")
        .and_then(Value::as_object)
        .unwrap_or(&EMPTY)
}

pub fn count_metadata_items(issue: &Map<String, Value>) -> usize {
    issue_metadata_map(issue).len()
}

/// Preserve candidate order and duplicates; only filter keys already present at the top level.
fn missing_keys<'a, 'issue>(
    issue: &'issue Map<String, Value>,
    keys: &'a [String],
) -> impl Iterator<Item = &'a str> + use<'a, 'issue> {
    let existing = issue_metadata_map(issue);
    keys.iter()
        .map(String::as_str)
        .filter(move |key| !existing.contains_key(*key))
}

pub fn metadata_keys_to_add<'a>(issue: &Map<String, Value>, keys: &'a [String]) -> Vec<&'a str> {
    missing_keys(issue, keys).collect()
}

pub fn metadata_headroom(issue: &Map<String, Value>, keys_to_add: &[String]) -> isize {
    METADATA_KEY_LIMIT
        - count_metadata_items(issue) as isize
        - missing_keys(issue, keys_to_add).count() as isize
}

/// True when a failed metadata write hit the native key-count limit.
pub fn is_metadata_limit_error(message: Option<&str>) -> bool {
    let text = message.unwrap_or("").to_lowercase();
    text.contains("metadata cannot exceed") || text.contains("metadata key limit")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IssueListPage {
    pub issues: Vec<Value>,
    pub has_more: bool,
    pub total: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanMetrics {
    pub issues_scanned: i64,
    pub metadata_items_inspected: i64,
    pub pages_fetched: i64,
    pub statuses_scanned: Vec<String>,
    pub early_stop_reason: Option<String>,
    pub total_reported: Option<i64>,
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(items) => !items.is_empty(),
    }
}

// Python `int(...)` on a string: surrounding whitespace, one sign, digits with
// single underscores between them.
fn python_int_from_str(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let valid = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits.chars().all(|ch| ch.is_ascii_digit() || ch == '_');
    if !valid {
        return None;
    }
    let cleaned: String = text.chars().filter(|&ch| ch != '_').collect();
    cleaned.parse().ok()
}

/// `int(total)` where an exception means `None`. Values outside i64 also map to
/// `None` (Python would keep an arbitrary-precision integer).
fn coerce_total(total: &Value) -> Option<i64> {
    match total {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number.as_i64().or_else(|| {
            let float = number.as_f64()?;
            (float.is_finite() && float.abs() < 9.0e18).then(|| float.trunc() as i64)
        }),
        Value::String(text) => python_int_from_str(text),
        _ => None,
    }
}

pub fn parse_issue_list_payload(payload: &Value) -> IssueListPage {
    match payload {
        Value::Array(items) => IssueListPage {
            issues: items.clone(),
            has_more: false,
            total: Some(items.len() as i64),
        },
        Value::Object(map) => {
            let issues = match map.get("issues") {
                Some(Value::Array(items)) => items.clone(),
                _ => Vec::new(),
            };
            IssueListPage {
                issues,
                has_more: map.get("has_more").is_some_and(truthy),
                total: map.get("total").and_then(coerce_total),
            }
        }
        _ => IssueListPage {
            issues: Vec::new(),
            has_more: false,
            total: Some(0),
        },
    }
}

/// Request-supplied inputs for the bounded scan. `pages` stands in for the raw
/// `issue list` payloads the CLI would return, consumed in request order.
#[derive(Debug, Default, Deserialize)]
pub struct ScanRequest {
    pub pages: Vec<Value>,
    #[serde(default)]
    pub statuses: Option<Vec<Option<String>>>,
    #[serde(default)]
    pub max_issues_scanned: Option<i64>,
    #[serde(default)]
    pub metrics: Option<ScanMetrics>,
    /// Early-stop predicate: fires once this many pages have been fetched.
    #[serde(default)]
    pub early_stop_pages_fetched: Option<i64>,
    /// Early-stop predicate: fires once this many rows have been collected.
    #[serde(default)]
    pub early_stop_issues_collected: Option<usize>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct PageRequest {
    pub status: Option<String>,
    pub offset: usize,
}

#[derive(Debug, Serialize)]
pub struct ScanResult {
    pub issues: Vec<Value>,
    pub metrics: ScanMetrics,
    /// The `issue list` requests the Python loop would have issued, in order.
    pub requests: Vec<PageRequest>,
}

fn set_reason(metrics: &mut ScanMetrics, reason: &str) {
    if metrics
        .early_stop_reason
        .as_deref()
        .is_none_or(str::is_empty)
    {
        metrics.early_stop_reason = Some(reason.to_owned());
    }
}

fn reason_set(metrics: &ScanMetrics) -> bool {
    metrics
        .early_stop_reason
        .as_deref()
        .is_some_and(|r| !r.is_empty())
}

pub fn iter_issue_pages_bounded(request: ScanRequest) -> Result<ScanResult, OpsError> {
    const MAX: &str = "max_issues_scanned";
    let mut metrics = request.metrics.unwrap_or_default();
    let statuses = match request.statuses {
        Some(list) if !list.is_empty() => list,
        _ => vec![None],
    };
    let max = request.max_issues_scanned;
    let mut sources = request.pages.into_iter();
    let mut issues: Vec<Value> = Vec::new();
    let mut requests = Vec::new();
    for status in statuses {
        let status = status.filter(|s| !s.is_empty());
        if max.is_some_and(|max| metrics.issues_scanned >= max) {
            set_reason(&mut metrics, MAX);
            break;
        }
        let label = status.clone().unwrap_or_else(|| "all".to_owned());
        if !metrics.statuses_scanned.contains(&label) {
            metrics.statuses_scanned.push(label);
        }
        let mut offset = 0;
        loop {
            if max.is_some_and(|max| metrics.issues_scanned >= max) {
                set_reason(&mut metrics, MAX);
                break;
            }
            requests.push(PageRequest {
                status: status.clone(),
                offset,
            });
            let payload = sources.next().ok_or_else(|| {
                OpsError::invalid_request("pages exhausted before the scan ended")
            })?;
            let info = parse_issue_list_payload(&payload);
            let mut page = info.issues;
            metrics.pages_fetched += 1;
            if let Some(total) = info.total {
                metrics.total_reported = Some(total);
            }
            if page.is_empty() {
                break;
            }
            if let Some(max) = max {
                let remaining = (max - metrics.issues_scanned).max(0) as usize;
                if remaining == 0 {
                    set_reason(&mut metrics, MAX);
                    break;
                }
                if page.len() > remaining {
                    page.truncate(remaining);
                    set_reason(&mut metrics, MAX);
                }
            }
            for row in &page {
                let row = row
                    .as_object()
                    .ok_or_else(|| OpsError::invalid_request("issue rows must be JSON objects"))?;
                metrics.issues_scanned += 1;
                metrics.metadata_items_inspected += count_metadata_items(row) as i64;
            }
            offset += page.len();
            issues.extend(page);
            let early = request
                .early_stop_pages_fetched
                .is_some_and(|n| metrics.pages_fetched >= n)
                || request
                    .early_stop_issues_collected
                    .is_some_and(|n| issues.len() >= n);
            if early {
                set_reason(&mut metrics, "early_stop_predicate");
                break;
            }
            if reason_set(&metrics) || !info.has_more {
                break;
            }
        }
    }
    Ok(ScanResult {
        issues,
        metrics,
        requests,
    })
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    ParseMetadataValue {
        value: Value,
    },
    Metadata {
        issue: Map<String, Value>,
        key: String,
        #[serde(default)]
        default: Value,
    },
    AsList {
        value: Value,
    },
    IssueMetadataMap {
        issue: Map<String, Value>,
    },
    CountMetadataItems {
        issue: Map<String, Value>,
    },
    MetadataKeysToAdd {
        issue: Map<String, Value>,
        keys: Vec<String>,
    },
    MetadataHeadroom {
        issue: Map<String, Value>,
        keys_to_add: Vec<String>,
    },
    IsMetadataLimitError {
        #[serde(default)]
        message: Option<String>,
    },
    ParseIssueListPayload {
        payload: Value,
    },
    IterIssuePagesBounded(ScanRequest),
}

pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid metadata operation or arguments"))?;
    Ok(match request {
        Request::ParseMetadataValue { value } => parse_metadata_value(value),
        Request::Metadata {
            issue,
            key,
            default,
        } => metadata(&issue, &key, default),
        Request::AsList { value } => Value::Array(as_list(value)),
        Request::IssueMetadataMap { issue } => Value::Object(issue_metadata_map(&issue).clone()),
        Request::CountMetadataItems { issue } => json!(count_metadata_items(&issue)),
        Request::MetadataKeysToAdd { issue, keys } => json!(metadata_keys_to_add(&issue, &keys)),
        Request::MetadataHeadroom { issue, keys_to_add } => {
            json!(metadata_headroom(&issue, &keys_to_add))
        }
        Request::IsMetadataLimitError { message } => {
            json!(is_metadata_limit_error(message.as_deref()))
        }
        Request::ParseIssueListPayload { payload } => json!(parse_issue_list_payload(&payload)),
        Request::IterIssuePagesBounded(scan) => json!(iter_issue_pages_bounded(scan)?),
    })
}
