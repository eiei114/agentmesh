//! Decode synthetic CLI results. Neither decoder runs a command or decides
//! whether to start a daemon.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, value::RawValue, Deserializer, Value};

mod python_printable;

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
    let stdout = normalize_integer_zero(stdout);
    let payload = match serde_json::from_str::<Value>(&stdout) {
        Ok(Value::Object(payload)) => payload,
        Ok(_) => return unknown("daemon_status_not_object"),
        Err(_) => return unknown("daemon_status_unparsable"),
    };
    let status = match payload.get("status") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        Some(value) if truthy(value) => {
            // Only the diagnostic string needs source order. Keep the regular
            // Value parser and its validation for the rest of the payload.
            let raw: BTreeMap<String, &RawValue> =
                serde_json::from_str(&stdout).expect("validated daemon payload");
            python_repr(value, raw["status"].get())
        }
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

// Python decodes the JSON token -0 as integer zero; serde_json treats it as
// negative floating-point zero. Replace just its sign with JSON whitespace,
// leaving strings and floating-point spellings untouched.
fn normalize_integer_zero(input: &str) -> Cow<'_, str> {
    if !input.contains("-0") {
        return Cow::Borrowed(input);
    }

    let bytes = input.as_bytes();
    let mut normalized = Cow::Borrowed(input);
    let mut in_string = false;
    let mut escaped = false;
    let is_space = |b| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    for (i, &byte) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if in_string && byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            in_string = !in_string;
        } else if !in_string
            && byte == b'-'
            && bytes.get(i + 1) == Some(&b'0')
            && (i == 0 || is_space(bytes[i - 1]) || matches!(bytes[i - 1], b'[' | b',' | b':'))
            && bytes
                .get(i + 2)
                .is_none_or(|&next| is_space(next) || matches!(next, b']' | b'}' | b','))
        {
            normalized.to_mut().replace_range(i..i + 1, " ");
        }
    }
    normalized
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
fn python_repr(value: &Value, raw: &str) -> String {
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
            let raw_items: Vec<&RawValue> =
                serde_json::from_str(raw).expect("validated status array");
            let parts: Vec<_> = items
                .iter()
                .zip(raw_items)
                .map(|(item, raw)| python_repr(item, raw.get()))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(fields) => {
            let parts: Vec<_> = source_order_fields(raw)
                .into_iter()
                .map(|(key, raw)| {
                    format!(
                        "{}: {}",
                        quote_string(&key),
                        python_repr(&fields[&key], raw)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

// The JSON was already validated. Let serde_json read each token (including
// nested values and escaped keys); only step over the object delimiters here.
fn source_order_fields(raw: &str) -> Vec<(String, &str)> {
    fn prefix(input: &str) -> (&str, &str) {
        let mut values = Deserializer::from_str(input).into_iter::<&RawValue>();
        let value = values.next().expect("JSON token").expect("validated JSON");
        (value.get(), input[values.byte_offset()..].trim_start())
    }

    let mut fields: Vec<(String, &str)> = Vec::new();
    let mut slots = HashMap::new();
    let mut rest = raw.strip_prefix('{').expect("status object").trim_start();
    while !rest.starts_with('}') {
        let (key, after_key) = prefix(rest);
        let key: String = serde_json::from_str(key).expect("validated object key");
        let (value, after_value) = prefix(after_key.strip_prefix(':').expect("object colon"));
        // Python replaces a duplicate's value without moving its first slot.
        let slot = *slots.entry(key.clone()).or_insert(fields.len());
        if slot == fields.len() {
            fields.push((key, value));
        } else {
            fields[slot].1 = value;
        }
        rest = after_value
            .strip_prefix(',')
            .unwrap_or(after_value)
            .trim_start();
    }
    fields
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
            c if !python_printable::is_printable(c) => {
                let n = u32::from(c);
                if n <= 0xff {
                    let _ = write!(result, "\\x{n:02x}");
                } else if n <= 0xffff {
                    let _ = write!(result, "\\u{n:04x}");
                } else {
                    let _ = write!(result, "\\U{n:08x}");
                }
            }
            c => result.push(c),
        }
    }
    result.push(quote);
    result
}
