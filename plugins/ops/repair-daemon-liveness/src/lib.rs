//! Decode synthetic CLI results. Neither decoder runs a command or decides
//! whether to start a daemon.

use std::fmt::Write as _;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

/// Decode the result of `daemon status --output json`.
pub fn daemon_status(exit_code: i64, stdout: &str, stderr: &str) -> Value {
    fn unknown(reason: &str) -> Value {
        json!({ "status": "unknown", "reason": reason, "verified": false })
    }

    if exit_code != 0 {
        // Python chooses the first nonempty stream *before* stripping it.
        let reason = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "daemon_status_failed"
        };
        let reason: String = reason
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            .chars()
            .take(300)
            .collect();
        return unknown(&reason);
    }
    let payload = match serde_json::from_str::<Value>(stdout) {
        Ok(Value::Object(payload)) => payload,
        Ok(_) => return unknown("daemon_status_not_object"),
        Err(_) => return unknown("daemon_status_unparsable"),
    };
    let status = match payload.get("status") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        Some(value) if truthy(value) => python_repr(value),
        _ => "unknown".to_owned(),
    };
    let pid = payload.get("pid").unwrap_or(&Value::Null);
    // Python bool is a subclass of int. Floats and numeric strings are not.
    let positive_int = pid.as_u64().is_some_and(|n| n > 0) || pid.as_bool() == Some(true);
    json!({
        "status": status,
        "pid": pid,
        "daemon_id": payload.get("daemon_id"),
        "profile": payload.get("profile"),
        "verified": matches!(status.as_str(), "running" | "online") && positive_int,
    })
}

/// Decode the informational `runtime list --output json` result.
pub fn local_runtime_online(exit_code: i64, stdout: &str) -> Value {
    fn unknown(reason: &str) -> Value {
        json!({ "online": null, "reason": reason })
    }

    if exit_code != 0 {
        return unknown("runtime_list_failed");
    }
    let rows = match serde_json::from_str::<Value>(stdout) {
        Ok(Value::Array(rows)) => rows,
        Ok(_) => return unknown("runtime_list_not_array"),
        Err(_) => return unknown("runtime_list_unparsable"),
    };
    // Only a string can stringify to "online". Non-object rows still count
    // toward total, and whitespace around a status is not ignored.
    let online = rows
        .iter()
        .filter(|row| {
            row.get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| status.to_lowercase() == "online")
        })
        .count();
    json!({ "online": online, "total": rows.len(), "reason": null })
}

/// Handle one request with `operation`, `exit_code`, `stdout`, and `stderr`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let operation = request.get("operation").and_then(Value::as_str);
    let exit_code = request
        .get("exit_code")
        .and_then(Value::as_i64)
        .ok_or_else(|| OpsError::invalid_request("exit_code must be an integer"))?;
    let read_stream = |key| {
        request
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
    };
    let stdout = read_stream("stdout")?;
    let stderr = read_stream("stderr")?;
    match operation {
        Some("daemon_status") => Ok(daemon_status(exit_code, stdout, stderr)),
        Some("local_runtime_online") => Ok(local_runtime_online(exit_code, stdout)),
        _ => Err(OpsError::invalid_request(
            "operation must be daemon_status or local_runtime_online",
        )),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

// A truthy non-string daemon status is echoed in Python's display form. This
// never makes it eligible for verification; it is only a diagnostic label.
fn python_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => match number.as_f64().filter(|_| number.is_f64()) {
            Some(float) => {
                let text = format!("{float:?}");
                match text.split_once('e') {
                    Some((mantissa, exponent)) => {
                        let exponent: i32 = exponent.parse().expect("Rust float exponent");
                        format!("{mantissa}e{exponent:+03}")
                    }
                    None => text,
                }
            }
            None => number.to_string(),
        },
        Value::String(text) => quote_string(text),
        Value::Array(items) => {
            let parts: Vec<_> = items.iter().map(python_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(fields) => {
            let parts: Vec<_> = fields
                .iter()
                .map(|(key, item)| format!("{}: {}", quote_string(key), python_repr(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn quote_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut result = String::from(quote);
    for c in text.chars() {
        match c {
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            c if c == quote || c == '\\' => {
                result.push('\\');
                result.push(c);
            }
            c if (c.is_control() || c.is_whitespace()) && c != ' ' => {
                let n = u32::from(c);
                if n <= 0xff {
                    let _ = write!(result, "\\x{n:02x}");
                } else {
                    let _ = write!(result, "\\u{n:04x}");
                }
            }
            c => result.push(c),
        }
    }
    result.push(quote);
    result
}
