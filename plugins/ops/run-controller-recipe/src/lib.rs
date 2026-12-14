//! Deterministic port of the `workflow-audit` controller recipe's result
//! projection.
//!
//! `workflow_audit` in the vault's `run-controller-recipe.py` combines three
//! already-collected audit reports (stalled work, workflow health, and
//! execution-lane health) and reduces them to a compact result: counts, finding
//! codes and a lane blocker, never the findings or log bodies themselves.
//!
//! The crate ports that reduction only. The caller supplies the three report
//! payloads and the two metrics-record values that Python obtains from
//! `ctx.record("stalled-work-audit", ...)` and
//! `ctx.record("workflow-health-audit", ...)`; nothing here runs a recipe
//! entry point, a collector, a Multica call, git or a file write.
//!
//! The result carries Python's `result()` defaults: `schema_version` 1,
//! `ok` true and `needs_ai` false, plus `reason` `completed`.
//!
//! Request shape:
//!
//! ```json
//! {
//!   "stalled": { "count": 2, "applied_comments": [] },
//!   "health": { "findings": [{ "code": "repo_main_behind" }] },
//!   "lane": { "alert": false, "lane_blocker": {} },
//!   "metrics_records": [{ "applied": false }, { "applied": false }]
//! }
//! ```
//!
//! Known bounds (Python raises where these would silently change the value):
//! `stalled`, `health` and `lane` must be objects; `metrics_records` must hold
//! exactly two values; an action list must be absent, falsy or an array; and
//! `health.findings` must be absent, falsy or an array of objects. A truthy
//! value of another shape is reported as an `invalid_request` error instead of
//! becoming Python's `invalid_state` document.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// `(report field, result field)` pairs whose Python `len(value or [])`
/// becomes a count. The stalled report names the reconciliation list
/// `applied_status_reconciliation` while the result key is
/// `applied_reconciliation`.
const ACTION_FIELDS: [(&str, &str); 3] = [
    ("applied_comments", "applied_comments"),
    ("applied_status_reconciliation", "applied_reconciliation"),
    ("applied_reroutes", "applied_reroutes"),
];

fn invalid(message: &str) -> OpsError {
    OpsError::invalid_request(message)
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn require_object<'a>(
    request: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    request
        .get(field)
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(&format!("{field} must be an object")))
}

/// `len(report.get(field) or [])`.
fn list_len(report: &Map<String, Value>, field: &str) -> Result<usize, OpsError> {
    let value = report.get(field).unwrap_or(&Value::Null);
    if !truthy(value) {
        return Ok(0);
    }
    value
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| invalid(&format!("{field} must be a list or empty")))
}

/// `[finding.get("code") or finding.get("kind") for finding in findings]`.
fn finding_codes(health: &Map<String, Value>) -> Result<Vec<Value>, OpsError> {
    let value = health.get("findings").unwrap_or(&Value::Null);
    let items = match value {
        Value::Array(items) => items.as_slice(),
        _ if !truthy(value) => &[],
        _ => return Err(invalid("health findings must be a list or empty")),
    };
    items
        .iter()
        .map(|finding| {
            let finding = finding
                .as_object()
                .ok_or_else(|| invalid("health findings entries must be objects"))?;
            let code = finding.get("code").unwrap_or(&Value::Null);
            Ok(if truthy(code) {
                code.clone()
            } else {
                finding.get("kind").cloned().unwrap_or(Value::Null)
            })
        })
        .collect()
}

/// Build the compact `workflow-audit` result from supplied report payloads.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| invalid("request must be an object"))?;
    let stalled = require_object(request, "stalled")?;
    let health = require_object(request, "health")?;
    let lane = require_object(request, "lane")?;
    let metrics_records = request
        .get("metrics_records")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("metrics_records must be a list of two values"))?;
    if metrics_records.len() != 2 {
        return Err(invalid("metrics_records must be a list of two values"));
    }

    let mut fields = Map::new();
    fields.insert("reason".to_owned(), Value::String("completed".to_owned()));
    fields.insert(
        "stalled_count".to_owned(),
        stalled.get("count").cloned().unwrap_or_else(|| json!(0)),
    );
    for (report_field, result_field) in ACTION_FIELDS {
        fields.insert(
            result_field.to_owned(),
            json!(list_len(stalled, report_field)?),
        );
    }
    fields.insert(
        "finding_codes".to_owned(),
        Value::Array(finding_codes(health)?),
    );
    let alert = lane.get("alert").unwrap_or(&Value::Null);
    fields.insert("execution_lane_alert".to_owned(), json!(truthy(alert)));
    let blocker = lane.get("lane_blocker").unwrap_or(&Value::Null);
    fields.insert(
        "execution_lane_blocker".to_owned(),
        if truthy(blocker) {
            blocker.clone()
        } else {
            json!({})
        },
    );
    fields.insert(
        "metrics_records".to_owned(),
        Value::Array(metrics_records.clone()),
    );

    let mut result = Map::new();
    result.insert("schema_version".to_owned(), json!(1));
    result.insert("ok".to_owned(), json!(true));
    result.insert("needs_ai".to_owned(), json!(false));
    result.extend(fields);
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_reports_project_defaults() {
        let result = handle(json!({
            "stalled": {},
            "health": {},
            "lane": {},
            "metrics_records": [{}, {}]
        }))
        .expect("empty reports are valid");
        assert_eq!(result["schema_version"], 1);
        assert_eq!(result["ok"], true);
        assert_eq!(result["needs_ai"], false);
        assert_eq!(result["stalled_count"], 0);
        assert_eq!(result["applied_comments"], 0);
        assert_eq!(result["applied_reconciliation"], 0);
        assert_eq!(result["applied_reroutes"], 0);
        assert_eq!(result["finding_codes"], json!([]));
        assert_eq!(result["execution_lane_alert"], false);
        assert_eq!(result["execution_lane_blocker"], json!({}));
    }

    #[test]
    fn truthiness_follows_python() {
        assert!(!truthy(&json!(null)));
        assert!(!truthy(&json!(false)));
        assert!(!truthy(&json!(0)));
        assert!(!truthy(&json!("")));
        assert!(!truthy(&json!([])));
        assert!(!truthy(&json!({})));
        assert!(truthy(&json!("0")));
        assert!(truthy(&json!([null])));
        assert!(truthy(&json!({"a": 0})));
    }

    #[test]
    fn malformed_shapes_are_rejected() {
        assert!(handle(json!([])).is_err());
        assert!(handle(json!({"stalled": {}, "health": {}, "lane": {}})).is_err());
        assert!(handle(json!({
            "stalled": {},
            "health": {},
            "lane": {},
            "metrics_records": []
        }))
        .is_err());
        assert!(handle(json!({
            "stalled": {"applied_comments": "present"},
            "health": {},
            "lane": {},
            "metrics_records": [{}, {}]
        }))
        .is_err());
        assert!(handle(json!({
            "stalled": {},
            "health": {"findings": [1]},
            "lane": {},
            "metrics_records": [{}, {}]
        }))
        .is_err());
    }
}
