//! Pi maintenance-only policy decisions (unstable).
//!
//! This crate ports `pi_maintenance.py`: `load`, `in_scope`,
//! `new_work_allowed` and `weekly_dependabot`. `POLICY_PATH` is kept only as
//! documentation; the vault wrapper reads the file and passes its text.
//! Python remains authoritative until a separate owner decision switches a
//! controller.
//!
//! The crate is pure: no file, Multica, network or git access, and no state.
//!
//! The decisions are identity comparisons, not truthiness: only a JSON `false`
//! disables new work, and only a JSON `true` inside an object turns the weekly
//! lane on. `schema_version` follows Python's `!= 1`, so `1`, `1.0` and `true`
//! are all equal to `1` there and are accepted; `2`, `"1"` and `null` are not.

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};

/// `POLICY_PATH`, relative to the vault root. Documentation only.
pub const POLICY_PATH: &str =
    "4_Project/Multica-Agent-Strategy/Registry/pi-maintenance-policy.json";

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `str()` of a JSON value, best effort for floats and containers.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Python `value != 1` is false: `1`, `1.0` and `True` all equal 1.
fn equals_one(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i == 1
            } else if n.is_u64() {
                false
            } else {
                n.as_f64().is_some_and(|f| f == 1.0)
            }
        }
        _ => false,
    }
}

/// `load`: the policy object, or `{}` when it is unreadable or not valid.
pub fn load_policy(text: &str) -> Value {
    let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(text) else {
        return Value::Object(Map::new());
    };
    let version_ok = raw.get("schema_version").is_some_and(equals_one);
    let prefix_ok = raw.get("project_key_prefix").is_some_and(truthy);
    if version_ok && prefix_ok {
        Value::Object(raw)
    } else {
        Value::Object(Map::new())
    }
}

/// `in_scope`: a non-empty prefix and a key that starts with it.
pub fn in_scope(key: &Value, policy: &Map<String, Value>) -> bool {
    let prefix = match policy.get("project_key_prefix") {
        Some(value) if truthy(value) => py_str(value),
        _ => String::new(),
    };
    let key = if truthy(key) {
        py_str(key)
    } else {
        String::new()
    };
    !prefix.is_empty() && key.starts_with(&prefix)
}

/// `new_work_allowed`: only a JSON `false` in scope disables new work.
pub fn new_work_allowed(key: &Value, policy: &Map<String, Value>) -> bool {
    !(in_scope(key, policy) && policy.get("new_work") == Some(&Value::Bool(false)))
}

/// `weekly_dependabot`: only a JSON `true` inside an object enables the lane.
pub fn weekly_dependabot(key: &Value, policy: &Map<String, Value>) -> bool {
    in_scope(key, policy)
        && policy
            .get("dependabot_weekly")
            .and_then(Value::as_object)
            .is_some_and(|lane| lane.get("enabled") == Some(&Value::Bool(true)))
}

fn request_policy(request: &Map<String, Value>) -> Result<&Map<String, Value>, OpsError> {
    match request.get("policy") {
        Some(Value::Object(policy)) => Ok(policy),
        Some(_) => Err(OpsError::invalid_request("policy must be an object")),
        None => Err(OpsError::invalid_request("missing policy")),
    }
}

fn request_key(request: &Map<String, Value>) -> Result<&Value, OpsError> {
    request
        .get("key")
        .ok_or_else(|| OpsError::invalid_request("missing key"))
}

/// Dispatch one stdio request on its `op`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be an object"));
    };
    let Some(op) = request.get("op").and_then(Value::as_str) else {
        return Err(OpsError::invalid_request("op must be a string"));
    };
    match op {
        "load_policy" => match request.get("text") {
            Some(Value::String(text)) => Ok(load_policy(text)),
            _ => Err(OpsError::invalid_request("text must be a string")),
        },
        "in_scope" | "new_work_allowed" | "weekly_dependabot" => {
            let policy = request_policy(&request)?;
            let key = request_key(&request)?;
            let result = match op {
                "in_scope" => in_scope(key, policy),
                "new_work_allowed" => new_work_allowed(key, policy),
                _ => weekly_dependabot(key, policy),
            };
            Ok(Value::Bool(result))
        }
        _ => Err(OpsError::invalid_request(format!("unknown op: {op}"))),
    }
}
