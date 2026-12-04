//! `evidence_id` and `build_evidence_record`.
//!
//! The id is SHA-256 over Python's compact, key-sorted, `ensure_ascii=False`
//! UTF-8 JSON of the identity fields, so the bytes hashed here are the bytes
//! Python hashes.

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use crate::classify::classify;

/// The identity fields, in Python's `sort_keys=True` order.
const IDENTITY_KEYS: [&str; 7] = [
    "comment_id",
    "finding_url",
    "path",
    "pr_url",
    "repo",
    "summary",
    "title",
];

/// Python's `json.dumps(identity, ensure_ascii=False, sort_keys=True,
/// separators=(",", ":"))` for the identity fields of `record`.
#[must_use]
pub fn identity_payload(record: &Value) -> String {
    let null = Value::Null;
    let mut payload = String::from("{");
    for (position, key) in IDENTITY_KEYS.iter().enumerate() {
        if position > 0 {
            payload.push(',');
        }
        payload.push('"');
        payload.push_str(key);
        payload.push_str("\":");
        let value = record.get(*key).unwrap_or(&null);
        payload.push_str(&serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()));
    }
    payload.push('}');
    payload
}

/// `sha256:` plus the lowercase hex digest of [`identity_payload`].
///
/// Python encodes with `errors="replace"`; a Rust string cannot carry a lone
/// surrogate, so there is nothing to replace.
#[must_use]
pub fn evidence_id(record: &Value) -> String {
    let digest = Sha256::digest(identity_payload(record).as_bytes());
    format!("sha256:{}", hex::encode(digest))
}

/// Python's truthiness, used by `finding.get("category") or ...`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// `build_evidence_record`: classify the finding, then stamp its id.
pub fn build_evidence_record(
    finding: &Value,
    observed_at: &Value,
    repo: &Value,
    pr_url: &Value,
    pr_number: &Value,
    source_issue_key: &Value,
) -> Result<Value, OpsError> {
    let field = |name: &str| finding.get(name).cloned().unwrap_or(Value::Null);
    // The classifier order is title, summary, path, category.
    let classification = classify(&[
        field("title"),
        field("summary"),
        field("path"),
        field("category"),
    ])?;
    let category = if truthy(&field("category")) {
        field("category")
    } else {
        field("classification")
    };
    let mut record = Map::new();
    record.insert("schema_version".to_owned(), Value::from(1));
    record.insert("observed_at".to_owned(), observed_at.clone());
    record.insert("source".to_owned(), Value::from("coderabbit-monitor"));
    record.insert("repo".to_owned(), repo.clone());
    record.insert("pr_url".to_owned(), pr_url.clone());
    record.insert("pr_number".to_owned(), pr_number.clone());
    record.insert("source_issue_key".to_owned(), source_issue_key.clone());
    record.insert("finding_url".to_owned(), field("finding_url"));
    record.insert("comment_id".to_owned(), field("comment_id"));
    record.insert("path".to_owned(), field("path"));
    record.insert("category".to_owned(), category);
    record.insert("title".to_owned(), field("title"));
    record.insert("summary".to_owned(), field("summary"));
    let classification = classification.to_json();
    for (key, value) in classification
        .as_object()
        .expect("classification is an object")
    {
        record.insert(key.clone(), value.clone());
    }
    let identity_source = Value::Object(record.clone());
    record.insert(
        "evidence_id".to_owned(),
        Value::String(evidence_id(&identity_source)),
    );
    Ok(Value::Object(record))
}
