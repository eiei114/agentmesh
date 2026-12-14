//! Offline metadata helpers ported from `autopilot_common.py`.

use std::borrow::Cow;

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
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
    })
}
