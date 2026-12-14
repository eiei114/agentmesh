//! Read-only helpers for review thread data. Parsed verdicts are not approval.

mod digest;
mod wire;

pub use digest::digest;
pub use wire::handle_json;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

pub const MARKER: &str = "REVIEW_THREAD_VERDICT_JSON ";
pub const BOTS: [&str; 2] = ["coderabbitai", "coderabbitai[bot]"];
const MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_ROWS: usize = 12;

pub fn bot_thread(thread: &Value) -> bool {
    let Some(comments) = thread.get("comments") else {
        return false;
    };
    if comments
        .pointer("/pageInfo/hasNextPage")
        .is_some_and(truthy)
    {
        return false;
    }
    let Some(nodes) = comments.get("nodes").and_then(Value::as_array) else {
        return false;
    };
    !nodes.is_empty()
        && nodes.iter().all(|row| {
            row.pointer("/author/__typename").and_then(Value::as_str) == Some("Bot")
                && row
                    .pointer("/author/login")
                    .and_then(Value::as_str)
                    .is_some_and(|login| BOTS.contains(&login))
        })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub fn native_verdicts(output: &Value) -> Vec<Value> {
    let Some(text) = output
        .as_str()
        .filter(|text| text.len() <= MAX_OUTPUT_BYTES)
    else {
        return Vec::new();
    };
    // Python splitlines() includes Unicode line boundaries. Treating CRLF as
    // two separators only adds an empty line, which cannot match MARKER.
    text.split([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .filter_map(|line| line.strip_prefix(MARKER))
    .filter_map(|row| serde_json::from_str::<Value>(row).ok())
    .filter(Value::is_object)
    .take(MAX_ROWS)
    .collect()
}

pub fn fingerprint(thread: &Value, head: &Value) -> serde_json::Result<String> {
    digest(&json!({ "head": head, "thread": thread }))
}

pub fn handle(request: Value) -> Result<Value, OpsError> {
    let required = |key| {
        request
            .get(key)
            .ok_or_else(|| OpsError::invalid_request(format!("missing {key}")))
    };
    match request.get("op").and_then(Value::as_str) {
        Some("bot_thread") => {
            let thread = required("thread")?;
            if !thread.is_object() {
                return Err(OpsError::invalid_request("thread must be an object"));
            }
            Ok(json!(bot_thread(thread)))
        }
        Some("native_verdicts") => Ok(Value::Array(native_verdicts(required("output")?))),
        Some("digest") => wire::digest_response(digest(required("value")?)),
        Some("fingerprint") => {
            wire::digest_response(fingerprint(required("thread")?, required("head")?))
        }
        _ => Err(OpsError::invalid_request("unknown or missing op")),
    }
}
