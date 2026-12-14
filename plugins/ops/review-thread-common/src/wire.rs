use std::collections::BTreeMap;

use agentmesh_ops_kit::{parse_request, OpsError};
use serde_json::{json, value::RawValue, Value};

use crate::{digest::raw_digest, handle};

/// Handle stdin without rounding large integers before computing a digest.
pub fn handle_json(input: &str) -> Result<Value, OpsError> {
    let Ok(fields) = serde_json::from_str::<BTreeMap<String, &RawValue>>(input) else {
        return parse_request(input).and_then(handle);
    };
    let required = |key| {
        fields
            .get(key)
            .map(|value| value.get())
            .ok_or_else(|| OpsError::invalid_request(format!("missing {key}")))
    };
    let op = fields
        .get("op")
        .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok());
    let result = match op.as_deref() {
        Some("digest") => raw_digest(required("value")?),
        Some("fingerprint") => raw_digest(&format!(
            "{{\"head\":{},\"thread\":{}}}",
            required("head")?,
            required("thread")?
        )),
        _ => return parse_request(input).and_then(handle),
    };
    digest_response(result)
}

pub(crate) fn digest_response(result: serde_json::Result<String>) -> Result<Value, OpsError> {
    result
        .map(|digest| json!(digest))
        .map_err(|_| OpsError::invalid_request("invalid JSON value for digest"))
}
