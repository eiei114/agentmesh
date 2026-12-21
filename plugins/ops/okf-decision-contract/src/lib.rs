//! Any Decision Record metadata normalization (unstable).
//!
//! This crate ports `okf_decision_contract.py`: the six value sets,
//! `DecisionContractError`, `_token`, `_string_tuple`, `_decision_status`,
//! `normalize_decision_metadata` and `serves_default`. Defaults, aliases,
//! guard order and error messages match the module. Python remains
//! authoritative until a separate owner decision switches a caller.
//!
//! The crate is pure: no file, clock, process, network or Multica access.
//!
//! Type boundary: frontmatter token fields (`decision_status`, `status`,
//! `decision_kind`, `recorded_by`, `review_status`, `adoption_mode`, `impact`)
//! must be strings or `null`. Python would coerce other types with `str()`;
//! this port rejects them as `invalid_request` instead. List items and scalar
//! values for `source_refs` / `supersedes` may be strings, integers or
//! booleans (`str()` of those is reproduced); floats and nested containers
//! are `invalid_request`.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

const DECISION_STATUSES: [&str; 5] = ["candidate", "adopted", "rejected", "deferred", "superseded"];
const DECISION_KINDS: [&str; 6] = [
    "technical",
    "product",
    "process",
    "tool",
    "naming",
    "non_goal",
];
const RECORDED_BY: [&str; 3] = ["ai", "human", "system"];
const REVIEW_STATUSES: [&str; 3] = ["unreviewed", "reviewed", "corrected"];
const ADOPTION_MODES: [&str; 3] = ["auto", "human", "candidate"];
const IMPACT_VALUES: [&str; 6] = [
    "normal",
    "security",
    "legal",
    "paid",
    "production",
    "irreversible",
];

/// Dispatch one stdio request.
///
/// # Errors
///
/// `invalid_request` for a malformed request, `failed` for a Decision Record
/// validation failure (Python's `DecisionContractError`).
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be a JSON object"));
    };
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "normalize_decision_metadata" => {
            let frontmatter = object_field(&request, "frontmatter")?;
            normalize_decision_metadata(frontmatter)
        }
        "serves_default" => {
            let metadata = object_field(&request, "metadata")?;
            Ok(Value::Bool(serves_default(metadata)))
        }
        "_decision_status" => {
            let frontmatter = object_field(&request, "frontmatter")?;
            Ok(json!({ "decision_status": decision_status(frontmatter)? }))
        }
        "_string_tuple" => {
            let value = request
                .get("value")
                .ok_or_else(|| OpsError::invalid_request("value is required"))?;
            Ok(json!({ "values": string_tuple(Some(value))? }))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn object_field<'a>(
    request: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    request
        .get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an object")))
}

/// Python `str.strip()` also removes `\x1c`-`\x1f`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

/// `_token`, for a value already known to be text.
fn token(text: &str) -> String {
    py_strip(text).to_lowercase().replace(['-', ' '], "_")
}

/// A frontmatter value that must be a string or `null`.
fn text_field<'a>(
    frontmatter: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a str>, OpsError> {
    match frontmatter.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{name} must be a string or null"
        ))),
    }
}

/// Non-blank (after `strip`) text, else `None`.
fn non_blank(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !py_strip(text).is_empty())
}

fn failed(message: String) -> OpsError {
    OpsError::failed(message)
}

/// `str(item)` for a string, integer or boolean.
fn scalar_text(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Null => Ok("None".to_owned()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(OpsError::invalid_request(
            "list items must be strings, integers, booleans or objects",
        )),
    }
}

/// Python truthiness of a scalar JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => !object.is_empty(),
    }
}

/// `_string_tuple`.
fn string_tuple(value: Option<&Value>) -> Result<Vec<String>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut values = Vec::new();
            for item in items {
                let text = match item {
                    Value::Object(object) => {
                        let picked = ["value", "target", "path"]
                            .iter()
                            .filter_map(|key| object.get(*key))
                            .find(|candidate| truthy(candidate));
                        match picked {
                            Some(picked) => scalar_text(picked)?,
                            None => String::new(),
                        }
                    }
                    other => scalar_text(other)?,
                };
                let text = py_strip(&text);
                if !text.is_empty() {
                    values.push(text.to_owned());
                }
            }
            Ok(values)
        }
        Some(Value::Object(_)) => Err(OpsError::invalid_request(
            "value must be null, a scalar or a list",
        )),
        Some(scalar) => {
            let text = scalar_text(scalar)?;
            let text = py_strip(&text);
            Ok(if text.is_empty() {
                Vec::new()
            } else {
                vec![text.to_owned()]
            })
        }
    }
}

/// `_decision_status`.
fn decision_status(frontmatter: &Map<String, Value>) -> Result<String, OpsError> {
    if let Some(explicit) = non_blank(text_field(frontmatter, "decision_status")?) {
        let value = token(explicit);
        let value = match value.as_str() {
            "approved" => "adopted".to_owned(),
            "ready" | "proposed" => "candidate".to_owned(),
            _ => value,
        };
        if !DECISION_STATUSES.contains(&value.as_str()) {
            return Err(failed(format!("invalid decision_status: {explicit}")));
        }
        return Ok(value);
    }

    let legacy = token(text_field(frontmatter, "status")?.unwrap_or(""));
    Ok(match legacy.as_str() {
        "approved" | "accepted" | "adopted" => "adopted",
        "ready" | "candidate" | "draft" | "proposed" => "candidate",
        "rejected" => "rejected",
        "deferred" => "deferred",
        "superseded" => "superseded",
        _ => "adopted",
    }
    .to_owned())
}

/// `normalize_decision_metadata`.
fn normalize_decision_metadata(frontmatter: &Map<String, Value>) -> Result<Value, OpsError> {
    let decision_status = decision_status(frontmatter)?;

    let raw_kind = non_blank(text_field(frontmatter, "decision_kind")?);
    let decision_kind = match raw_kind {
        None => None,
        Some(raw) => {
            let kind = token(raw);
            if matches!(kind.as_str(), "" | "null" | "none") {
                None
            } else if DECISION_KINDS.contains(&kind.as_str()) {
                Some(kind)
            } else {
                return Err(failed(format!("invalid decision_kind: {raw}")));
            }
        }
    };

    // `frontmatter.get("recorded_by", "human")`: only a missing key defaults;
    // an explicit null is `str(None)` in the message and fails the set.
    let recorded_by = match frontmatter.get("recorded_by") {
        None => "human".to_owned(),
        Some(Value::Null) => return Err(failed("invalid recorded_by: None".to_owned())),
        Some(Value::String(raw)) => {
            let value = token(raw);
            if !RECORDED_BY.contains(&value.as_str()) {
                return Err(failed(format!("invalid recorded_by: {raw}")));
            }
            value
        }
        Some(_) => {
            return Err(OpsError::invalid_request(
                "recorded_by must be a string or null",
            ))
        }
    };
    let automated = matches!(recorded_by.as_str(), "ai" | "system");

    let review_status = match non_blank(text_field(frontmatter, "review_status")?) {
        None => if automated { "unreviewed" } else { "reviewed" }.to_owned(),
        Some(raw) => {
            let value = token(raw);
            if !REVIEW_STATUSES.contains(&value.as_str()) {
                return Err(failed(format!("invalid review_status: {raw}")));
            }
            value
        }
    };

    let adoption_mode = match non_blank(text_field(frontmatter, "adoption_mode")?) {
        None => if decision_status == "candidate" {
            "candidate"
        } else if automated {
            "auto"
        } else {
            "human"
        }
        .to_owned(),
        Some(raw) => {
            let value = token(raw);
            if !ADOPTION_MODES.contains(&value.as_str()) {
                return Err(failed(format!("invalid adoption_mode: {raw}")));
            }
            value
        }
    };
    if decision_status == "candidate" && adoption_mode != "candidate" {
        return Err(failed(
            "candidate Decision Record must use adoption_mode: candidate".to_owned(),
        ));
    }
    if decision_status == "adopted" && adoption_mode == "candidate" {
        return Err(failed(
            "adopted Decision Record cannot use adoption_mode: candidate".to_owned(),
        ));
    }

    // `frontmatter.get("impact", "normal")`; null tokenizes to "" -> "normal".
    let impact = match frontmatter.get("impact") {
        None | Some(Value::Null) => "normal".to_owned(),
        Some(Value::String(raw)) => {
            let value = token(raw);
            let value = if value.is_empty() {
                "normal".to_owned()
            } else {
                value
            };
            if !IMPACT_VALUES.contains(&value.as_str()) {
                return Err(failed(format!("invalid impact: {raw}")));
            }
            value
        }
        Some(_) => return Err(OpsError::invalid_request("impact must be a string or null")),
    };

    Ok(json!({
        "decision_status": decision_status,
        "decision_kind": decision_kind,
        "recorded_by": recorded_by,
        "review_status": review_status,
        "adoption_mode": adoption_mode,
        "impact": impact,
        "source_refs": string_tuple(frontmatter.get("source_refs"))?,
        "supersedes": string_tuple(frontmatter.get("supersedes"))?,
    }))
}

/// `serves_default`.
fn serves_default(metadata: &Map<String, Value>) -> bool {
    metadata.get("decision_status").and_then(Value::as_str) == Some("adopted")
}
