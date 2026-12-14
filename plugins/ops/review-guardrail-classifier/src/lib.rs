//! CodeRabbit finding normalizer and guardrail classifier port.
//!
//! Ports `4_Project/Multica-Agent-Strategy/Scripts/review_guardrails.py` from
//! the owner vault: the deterministic classifier five live collectors share.
//! Python stays the authority until a separate owner decision switches a
//! collector to this build.
//!
//! The crate reads nothing and writes nothing. A request carries the finding
//! fields, the record scalars and the identity fields, exactly as the Python
//! caller would have passed them; see `README.md` for the wire shape.

mod classify;
mod evidence;
mod rules;
mod text;

pub use classify::{classify, normalize_finding_text, path_hint, Classification, UNCLASSIFIED};
pub use evidence::{build_evidence_record, evidence_id, identity_payload};
pub use rules::{GUARDRAIL_RULES, IMMEDIATE_RISK_TERMS};
pub use text::strip_coderabbit_header;

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};

const OPS: [&str; 4] = [
    "normalize_finding_text",
    "classify_guardrail",
    "evidence_id",
    "build_evidence_record",
];

fn required<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    request
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("missing {key}")))
}

fn required_object<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    let value = required(request, key)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(OpsError::invalid_request(format!(
            "{key} must be an object"
        )))
    }
}

/// The `values` positional arguments shared by the two classification ops.
fn values(request: &Map<String, Value>) -> Result<&Vec<Value>, OpsError> {
    required(request, "values")?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request("values must be an array"))
}

/// Handle one request document.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Some(object) = request.as_object() else {
        return Err(OpsError::invalid_request("request must be an object"));
    };
    match object.get("op").and_then(Value::as_str) {
        Some("normalize_finding_text") => {
            Ok(Value::String(normalize_finding_text(values(object)?)?))
        }
        Some("classify_guardrail") => Ok(classify(values(object)?)?.to_json()),
        Some("evidence_id") => Ok(Value::String(evidence_id(required_object(
            object, "record",
        )?))),
        Some("build_evidence_record") => Ok(build_evidence_record(
            required_object(object, "finding")?,
            required(object, "observed_at")?,
            required(object, "repo")?,
            required(object, "pr_url")?,
            required(object, "pr_number")?,
            required(object, "source_issue_key")?,
        )?),
        _ => Err(OpsError::invalid_request(format!(
            "unknown or missing op; expected one of {}",
            OPS.join(", ")
        ))),
    }
}
