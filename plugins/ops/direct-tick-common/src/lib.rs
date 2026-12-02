//! Decode captured tick stdout without running or assessing a tick.

use agentmesh_ops_kit::OpsError;
use serde_json::Value;

/// Decode `{"text": "<captured stdout>"}` into a JSON value.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let text = request
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("text must be a string"))?;
    Ok(json_output(text))
}

/// Parse the whole text first; otherwise return the last valid object line.
/// If neither succeeds, return JSON null.
pub fn json_output(text: &str) -> Value {
    let text = text.trim_matches(python_whitespace);
    if let Ok(value) = serde_json::from_str(text) {
        return value;
    }

    text.rsplit([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .map(|line| line.trim_matches(python_whitespace))
    .filter(|line| line.starts_with('{'))
    .find_map(|line| serde_json::from_str(line).ok())
    .unwrap_or(Value::Null)
}

// Python str.strip() includes these four additional separators.
fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmesh_ops_kit::{respond, EXIT_INVALID_REQUEST};
    use serde_json::json;

    #[test]
    fn invalid_request_is_not_a_successful_null_result() {
        for input in ["[]", "{}", r#"{"text":null}"#, r#"{"text":42}"#] {
            let (result, code) = respond(input, handle);
            assert_eq!(code, EXIT_INVALID_REQUEST);
            assert_eq!(result["error"]["kind"], json!("invalid_request"));
        }
        assert_eq!(respond(r#"{"text":"no JSON"}"#, handle), (Value::Null, 0));
    }
}
