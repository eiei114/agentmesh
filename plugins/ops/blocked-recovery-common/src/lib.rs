//! Read-only port of the blocked recovery ownership and assessment checks.
//!
//! Python's `owns_blocked` and `assessment_context` only read the policy and
//! issue metadata the caller already loaded. The port keeps that shape and
//! reads no policy file.
//!
//! Precision: Python integers are arbitrary precision and `assessment_context`
//! returns the decoded context unchanged. `serde_json::Value` stores every
//! number as `f64`, so a context carrying `18446744073709551617` would come
//! back as `1.8446744073709552e+19`. The readers therefore return [`Json`],
//! which keeps the decoded text, and the stdio binary and the exact-value tests
//! use [`handle_json`] instead of a `Value` request.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use agentmesh_ops_kit::OpsError;
use serde_json::{value::RawValue, Value};

const WINDOWS_WRITER: &str = "windows-tick";
const ROUTED_ASSESSOR: &str = "Pi Blocked Recovery Luna Assessor";

/// A JSON document kept as the exact text it was decoded from.
///
/// Compare [`Json::as_str`] with `serde_json::value::RawValue` fields to check
/// values `Value` cannot hold, such as a 64-bit-plus integer written inline.
#[derive(Clone, PartialEq, Eq)]
pub struct Json(String);

impl Json {
    fn from_raw(raw: &RawValue) -> Self {
        Self(raw.get().to_owned())
    }

    /// The decoded JSON text, unchanged.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parse the document into a [`Value`].
    ///
    /// Numbers outside `Value`'s precision round here. Use [`Json::as_str`]
    /// when the exact text matters.
    pub fn to_value(&self) -> Result<Value, serde_json::Error> {
        serde_json::from_str(&self.0)
    }
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for Json {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Json {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// Whether the supplied policy assigns blocked recovery to the Windows sweep.
pub fn owns_blocked(policy: &Value) -> bool {
    serde_json::value::to_raw_value(policy)
        .ok()
        .and_then(|raw| object(&raw).map(|fields| owns_blocked_raw(&fields)))
        .unwrap_or(false)
}

type Object<'a> = BTreeMap<String, &'a RawValue>;

fn object(value: &RawValue) -> Option<Object<'_>> {
    serde_json::from_str(value.get()).ok()
}

fn string(value: &RawValue) -> Option<String> {
    serde_json::from_str(value.get()).ok()
}

fn owns_blocked_raw(policy: &Object<'_>) -> bool {
    let Some(sweeper) = policy.get("sweeper").and_then(|raw| object(raw)) else {
        return false;
    };
    sweeper
        .get("enabled")
        .is_some_and(|raw| raw.get() == "true")
        && sweeper.get("writer").and_then(|raw| string(raw)).as_deref() == Some(WINDOWS_WRITER)
}

// Like Python, unwrap one encoded value at each metadata layer. Keep the
// decoded JSON raw so that unrelated fields never go through numeric parsing.
fn decode_metadata(value: &RawValue) -> Cow<'_, RawValue> {
    if let Some(text) = string(value) {
        let text =
            text.trim_matches(|ch: char| ch.is_whitespace() || ('\x1c'..='\x1f').contains(&ch));
        if matches!(text, "true" | "false")
            || text.starts_with(['{', '['])
            || (text.starts_with('"') && text.ends_with('"'))
        {
            return serde_json::from_str(text).map_or(Cow::Borrowed(value), Cow::Owned);
        }
    }
    Cow::Borrowed(value)
}

/// Return the decoded context object unchanged if it belongs to the routed
/// Windows assessor.
///
/// The result keeps the decoded JSON text, so a context supplied as a JSON
/// string keeps wide integers such as `18446744073709551617` exactly like the
/// Python function. A context supplied as an inline object has already lost
/// that precision inside the caller's [`Value`]; send such a request through
/// [`handle_json`] to keep it.
pub fn assessment_context(issue: &Value) -> Option<Json> {
    let raw = serde_json::value::to_raw_value(issue).ok()?;
    let context = assessment_context_raw(&object(&raw)?)?;
    Some(Json::from_raw(&context))
}

fn assessment_context_raw(issue: &Object<'_>) -> Option<Box<RawValue>> {
    let inner = issue.get("issue").and_then(|raw| object(raw));
    let issue = inner.as_ref().unwrap_or(issue);
    let metadata = decode_metadata(issue.get("metadata")?);
    let metadata = object(&metadata)?;
    let context = decode_metadata(metadata.get("blocked_recovery_context")?);
    let fields = object(&context)?;
    if string(fields.get("writer")?).as_deref() == Some(WINDOWS_WRITER)
        && string(fields.get("mode")?).as_deref() == Some("assess")
        && string(&decode_metadata(metadata.get("routed_agent")?)).as_deref()
            == Some(ROUTED_ASSESSOR)
    {
        Some(context.into_owned())
    } else {
        None
    }
}

/// Evaluate a raw JSON request, returning the result text unchanged.
///
/// This is the lossless entry point: numbers are never parsed, so the result is
/// exactly what Python returns, including integers wider than `u128`.
pub fn handle_json(input: &str) -> Result<Json, OpsError> {
    let request: Object<'_> = serde_json::from_str(input).map_err(|err| {
        OpsError::invalid_request(format!("request must be a JSON object: {err}"))
    })?;
    let required_object = |name| {
        request
            .get(name)
            .and_then(|raw| object(raw))
            .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an object")))
    };
    match request.get("op").and_then(|raw| string(raw)).as_deref() {
        Some("owns_blocked") => Ok(Json::from_raw(
            if owns_blocked_raw(&required_object("policy")?) {
                RawValue::TRUE
            } else {
                RawValue::FALSE
            },
        )),
        Some("assessment_context") => Ok(assessment_context_raw(&required_object("issue")?)
            .map_or_else(
                || Json(RawValue::NULL.get().to_owned()),
                |context| Json::from_raw(&context),
            )),
        _ => Err(OpsError::invalid_request("unknown or missing op")),
    }
}

/// Evaluate a request already parsed into a [`Value`].
///
/// Kept for the shared `agentmesh_ops_kit` contract. `Value` stores numbers as
/// `f64`, so this entry point cannot see a wide integer the caller already
/// parsed, and `check_parity` compares two such values as equal; the exact
/// tests in `tests/parity.rs` compare [`Json::as_str`] leaf text instead.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let input = serde_json::value::to_raw_value(&request)
        .map_err(|err| OpsError::invalid_request(err.to_string()))?;
    handle_json(input.get())?
        .to_value()
        .map_err(|err| OpsError::failed(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(metadata: &str) -> Value {
        serde_json::json!({ "issue": { "metadata": metadata } })
    }

    #[test]
    fn owns_blocked_needs_the_boolean_and_the_windows_writer() {
        assert!(owns_blocked(&serde_json::json!({
            "sweeper": { "enabled": true, "writer": "windows-tick" }
        })));
        assert!(!owns_blocked(&serde_json::json!({
            "sweeper": { "enabled": "true", "writer": "windows-tick" }
        })));
        assert!(!owns_blocked(&serde_json::json!({
            "sweeper": { "enabled": true, "writer": "macos-tick" }
        })));
        assert!(!owns_blocked(&serde_json::json!({})));
    }

    #[test]
    fn assessment_context_checks_writer_mode_and_routed_assessor() {
        let valid = r#"{"writer":"windows-tick","mode":"assess"}"#;
        let wired = issue(&format!(
            r#"{{"routed_agent":"{ROUTED_ASSESSOR}","blocked_recovery_context":{valid}}}"#
        ));
        assert_eq!(
            assessment_context(&wired).map(|context| context.as_str().to_owned()),
            Some(valid.to_owned())
        );

        for metadata in [
            format!(
                r#"{{"routed_agent":"{ROUTED_ASSESSOR}","blocked_recovery_context":{{"writer":"windows-tick","mode":"recover"}}}}"#
            ),
            format!(
                r#"{{"routed_agent":"{ROUTED_ASSESSOR}","blocked_recovery_context":{{"writer":"macos-tick","mode":"assess"}}}}"#
            ),
            String::from(
                r#"{"routed_agent":"Pi Blocked Recovery Codex Assessor","blocked_recovery_context":{"writer":"windows-tick","mode":"assess"}}"#,
            ),
            String::from(r#"{"routed_agent":"Pi Blocked Recovery Luna Assessor"}"#),
        ] {
            assert_eq!(assessment_context(&issue(&metadata)), None, "{metadata}");
        }
    }

    #[test]
    fn serialized_context_keeps_a_wide_integer() {
        let request: Value = serde_json::from_str(include_str!(
            "../testdata/wide-integer-serialized-context.input.json"
        ))
        .unwrap();
        let context = assessment_context(&request["issue"]).expect("valid context");
        assert_eq!(
            capability_value(context.as_str()),
            "123456789012345678901234567890"
        );
    }

    #[test]
    fn raw_request_keeps_an_inline_wide_integer() {
        let context = handle_json(include_str!("../testdata/large-integer-context.input.json"))
            .expect("valid request");
        assert_eq!(capability_value(context.as_str()), "18446744073709551617");
    }

    #[test]
    fn handle_returns_the_same_result_as_python_for_plain_requests() {
        assert_eq!(
            handle(serde_json::json!({
                "op": "owns_blocked",
                "policy": { "sweeper": { "enabled": true, "writer": "windows-tick" } }
            }))
            .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            handle(serde_json::json!({ "op": "assessment_context", "issue": {} })).unwrap(),
            Value::Null
        );
    }

    fn capability_value(context: &str) -> String {
        let context: BTreeMap<String, &RawValue> = serde_json::from_str(context).unwrap();
        let capabilities: BTreeMap<String, &RawValue> =
            serde_json::from_str(context["original_required_capabilities"].get()).unwrap();
        capabilities["value"].get().to_owned()
    }
}
