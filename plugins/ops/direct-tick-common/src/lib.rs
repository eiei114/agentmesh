//! Decode captured tick stdout without running or assessing a tick.
//!
//! The decoded document is written as the captured JSON text, so integers
//! outside `serde_json::Value`'s i64/u64 range keep every digit. Parsing and
//! re-serializing through `Value` would round them to the nearest `f64`.
//! `serde_json`'s `raw_value` feature only validates the syntax and leaves
//! `Value`'s numeric model, which other workspace crates share, unchanged.

use agentmesh_ops_kit::OpsError;
use serde_json::{value::RawValue, Value};

/// Handle one `{"text": "<captured stdout>"}` request.
///
/// Returns the JSON document to write to stdout: the captured text itself when
/// it decodes, otherwise `null`.
pub fn handle(input: &str) -> Result<String, OpsError> {
    let request: Value = serde_json::from_str(input)
        .map_err(|err| OpsError::invalid_request(format!("request is not JSON: {err}")))?;
    let text = request
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("text must be a string"))?;
    Ok(json_output_text(text))
}

/// `direct_tick_common.json_output` as a JSON document.
///
/// The whole text when it is one JSON document, otherwise the last trimmed line
/// that is a JSON object, otherwise `null`.
#[must_use]
pub fn json_output_text(text: &str) -> String {
    json_output(text).map_or_else(|| "null".to_owned(), |raw| raw.get().to_owned())
}

fn json_output(text: &str) -> Option<&RawValue> {
    let text = text.trim_matches(python_whitespace);
    if let Ok(raw) = serde_json::from_str::<&RawValue>(text) {
        return Some(raw);
    }

    text.rsplit([
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .map(|line| line.trim_matches(python_whitespace))
    .filter(|line| line.starts_with('{'))
    .find_map(|line| serde_json::from_str::<&RawValue>(line).ok())
}

// Python str.strip() includes these four additional separators.
fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_document_is_returned_as_captured() {
        assert_eq!(
            json_output_text(r#"{"tick": {"ok": true}}"#),
            r#"{"tick": {"ok": true}}"#
        );
        assert_eq!(json_output_text(" -25.0 "), "-25.0");
    }

    #[test]
    fn fallback_returns_the_last_object_line() {
        assert_eq!(
            json_output_text(
                "starting\r\n{\"result\":\"first\"}\r\n\t {\"result\":\"last\"} \r\n{\"oops\":}"
            ),
            r#"{"result":"last"}"#
        );
    }

    #[test]
    fn no_match_is_null() {
        for text in [
            "",
            "log only",
            "{\"unfinished\":",
            "prefix {\"not\":\"a line\"}",
        ] {
            assert_eq!(json_output_text(text), "null");
        }
    }

    #[test]
    fn integers_outside_the_value_range_keep_every_digit() {
        assert_eq!(
            json_output_text("18446744073709551617"),
            "18446744073709551617"
        );
        assert_eq!(
            json_output_text(
                "log\n{\"count\":18446744073709551617,\"negative\":-9223372036854775809}"
            ),
            r#"{"count":18446744073709551617,"negative":-9223372036854775809}"#
        );
    }

    #[test]
    fn trailing_text_is_not_a_whole_document() {
        assert_eq!(json_output_text("{\"count\":1} trailing"), "null");
    }

    #[test]
    fn invalid_requests_are_rejected() {
        for input in ["[]", "{}", r#"{"text":null}"#, r#"{"text":42}"#] {
            let err = handle(input).unwrap_err();
            assert_eq!(err.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
        }
        assert_eq!(handle(r#"{"text":"no JSON"}"#).unwrap(), "null");
    }
}
