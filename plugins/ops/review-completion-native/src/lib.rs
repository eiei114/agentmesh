//! Offline integrity checks for a decoded completion bundle, ported from
//! `review-completion-native.py` (`journal_digest` and the decoded-value seal,
//! schema and journal checks in `load_bundle`).
//!
//! A bundle is content-addressed: `payload_sha256` seals the payload and the
//! receipt's `journal_sha256` seals the receipt minus that key. Both digests
//! are Python's `digest_json` — SHA-256 over
//! `json.dumps(value, sort_keys=True, separators=(",", ":"),
//! ensure_ascii=False)` — so a bundle the vault wrote verifies here.
//!
//! The caller hands over an already-decoded bundle and seal. The crate never
//! opens a file, probes Multica, admits a receipt or writes anything back; the
//! path, symlink and 4 MiB file-size checks stay in the vault wrapper that
//! reads the file.

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

/// Rejection for a seal that is not a lowercase 64-character hex digest.
pub const REASON_BUNDLE_ID_INVALID: &str = "completion_bundle_id_invalid";
/// Rejection for a payload that does not match its seal.
pub const REASON_BUNDLE_DIGEST_INVALID: &str = "completion_bundle_digest_invalid";
/// Rejection for a receipt that does not match its own journal digest.
pub const REASON_JOURNAL_DIGEST_INVALID: &str = "completion_journal_digest_invalid";

fn failed(reason: &str) -> OpsError {
    OpsError::failed(reason)
}

// ---------------------------------------------------------------------------
// Python value spelling
// ---------------------------------------------------------------------------

/// `digest_json`: lowercase SHA-256 hex of Python's compact, key-sorted,
/// `ensure_ascii=False` UTF-8 JSON.
#[must_use]
pub fn digest_json(value: &Value) -> String {
    let mut canonical = String::new();
    write_canonical(value, &mut canonical);
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

/// `journal_digest`: the digest of a receipt without its own
/// `journal_sha256`, so the seal never hashes itself.
#[must_use]
pub fn journal_digest(receipt: &Map<String, Value>) -> String {
    let mut sealed = receipt.clone();
    sealed.remove("journal_sha256");
    digest_json(&Value::Object(sealed))
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number_spelling(number)),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            out.push('{');
            // Python's sort_keys compares strings by code point; UTF-8 byte
            // order is the same order, and sorting explicitly keeps the
            // spelling independent of serde_json's map feature.
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            for (position, key) in keys.into_iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_canonical(&fields[key], out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                // Python uses the lowercase `\u00XX` form for the remaining
                // control characters and leaves 0x7f and non-ASCII literal.
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn number_spelling(number: &serde_json::Number) -> String {
    if number.is_f64() {
        number
            .as_f64()
            .map_or_else(|| number.to_string(), float_spelling)
    } else {
        number.to_string()
    }
}

/// Python's `repr(float)` / `json.dumps` spelling.
///
/// Rust's `{:?}` already produces the shortest round-tripping digits and
/// switches to exponential form at the same exponent boundaries as Python
/// (`< -4` or `>= 16`). Only the exponent spelling differs: Python always
/// writes a sign and at least two digits (`1e+16`, `1e-05`).
fn float_spelling(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".to_owned()
        } else if value.is_sign_negative() {
            "-Infinity".to_owned()
        } else {
            "Infinity".to_owned()
        };
    }
    let shortest = format!("{value:?}");
    match shortest.split_once('e') {
        None => shortest,
        Some((mantissa, exponent)) => {
            let exponent: i32 = exponent.parse().unwrap_or_default();
            let sign = if exponent < 0 { '-' } else { '+' };
            format!("{mantissa}e{sign}{:02}", exponent.abs())
        }
    }
}

// ---------------------------------------------------------------------------
// Bundle checks
// ---------------------------------------------------------------------------

/// `load_bundle`'s checks over a decoded `<seal>.json` bundle and its seal.
///
/// Returns the payload with `bundle_id` stamped on, exactly as Python does.
/// Error precedence follows the Python function: the seal first, then the
/// schema and payload digest, then the journal digest.
pub fn load_bundle(seal: &Value, bundle: &Value) -> Result<Value, OpsError> {
    let seal = match seal {
        Value::String(text) if is_bundle_id(text) => text.as_str(),
        _ => return Err(failed(REASON_BUNDLE_ID_INVALID)),
    };
    let bundle = bundle
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("bundle must be an object"))?;
    let payload = bundle.get("payload").and_then(Value::as_object);
    // Python compares `schema_version != 1`, where `True == 1` and `1.0 == 1`
    // are both equal; `py_equals_one` keeps that numeric equality.
    if !bundle.get("schema_version").is_some_and(py_equals_one)
        || payload.is_none_or(|payload| {
            bundle.get("payload_sha256").and_then(Value::as_str) != Some(seal)
                || digest_json(&Value::Object(payload.clone())) != seal
        })
    {
        return Err(failed(REASON_BUNDLE_DIGEST_INVALID));
    }
    let payload = payload.ok_or_else(|| failed(REASON_BUNDLE_DIGEST_INVALID))?;
    let journal_matches = payload
        .get("receipt")
        .and_then(Value::as_object)
        .is_some_and(|receipt| {
            let expected = journal_digest(receipt);
            receipt.get("journal_sha256").and_then(Value::as_str) == Some(expected.as_str())
        });
    if !journal_matches {
        return Err(failed(REASON_JOURNAL_DIGEST_INVALID));
    }
    let mut loaded = payload.clone();
    loaded.insert("bundle_id".to_owned(), Value::String(seal.to_owned()));
    Ok(Value::Object(loaded))
}

fn is_bundle_id(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn py_equals_one(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() == Some(1.0),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Stdio request
// ---------------------------------------------------------------------------

/// Handle one `{"seal": <any>, "bundle": <object>}` request.
///
/// A rejected bundle is a handled failure: the kit writes
/// `{"error": {"kind": "failed", "message": "<reason>"}}` and exits 1. A
/// request that is not an object or lacks `seal`/`bundle` is an
/// `invalid_request` and exits 2. An explicit `"seal": null` is Python's
/// `seal=None`, so it is answered with
/// [`REASON_BUNDLE_ID_INVALID`].
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let seal = request
        .get("seal")
        .ok_or_else(|| OpsError::invalid_request("seal is required"))?;
    let bundle = request
        .get("bundle")
        .ok_or_else(|| OpsError::invalid_request("bundle is required"))?;
    load_bundle(seal, bundle)
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    fn digest_of(value: Value) -> String {
        digest_json(&value)
    }

    #[test]
    fn canonical_spelling_matches_python() {
        // Values printed by Python's json.dumps(ensure_ascii=False,
        // sort_keys=True, separators=(",", ":")).
        let text =
            "\u{0}\u{1}\u{7}\u{8}\t\n\u{b}\u{c}\r\u{1b}\u{1f}\"/\\\u{7f}\u{80}\u{2028}\u{2029}雪";
        let mut canonical = String::new();
        write_canonical(&Value::String(text.to_owned()), &mut canonical);
        assert_eq!(
            canonical,
            "\"\\u0000\\u0001\\u0007\\b\\t\\n\\u000b\\f\\r\\u001b\\u001f\\\"/\\\\\u{7f}\u{80}\u{2028}\u{2029}雪\""
        );
    }

    #[test]
    fn keys_are_sorted_by_code_point() {
        assert_eq!(
            digest_of(json!({"z": 1, "A": 2, "é": 3, "雪": 4, "😀": 5})),
            digest_of(json!({"😀": 5, "雪": 4, "é": 3, "A": 2, "z": 1}))
        );
    }

    #[test]
    fn float_spellings_match_python_repr() {
        for (value, expected) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1e-7, "1e-07"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1e20, "1e+20"),
            (2.5e-10, "2.5e-10"),
            (1.797_693_134_862_315_7e308, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(float_spelling(value), expected, "{value}");
        }
    }

    #[test]
    fn integer_and_float_spellings_stay_distinct() {
        // Python hashes 1 as "1" and 1.0 as "1.0", so their digests differ.
        assert_ne!(digest_of(json!(1)), digest_of(json!(1.0)));
    }

    #[test]
    fn non_object_bundle_is_a_request_shape_error() {
        let err = load_bundle(&Value::String("a".repeat(64)), &json!([1, 2])).unwrap_err();
        assert_eq!(err.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
        assert_eq!(err.message, "bundle must be an object");
    }

    #[test]
    fn seal_is_checked_before_the_bundle() {
        let err = load_bundle(&json!("../foreign"), &json!({"schema_version": 2})).unwrap_err();
        assert_eq!(err.message, REASON_BUNDLE_ID_INVALID);
    }

    #[test]
    fn digest_is_checked_before_the_journal() {
        let seal = "a".repeat(64);
        let err = load_bundle(
            &Value::String(seal.clone()),
            &json!({"schema_version": 1, "payload": {"receipt": "no"}, "payload_sha256": seal}),
        )
        .unwrap_err();
        assert_eq!(err.message, REASON_BUNDLE_DIGEST_INVALID);
    }

    #[test]
    fn schema_version_follows_python_numeric_equality() {
        let mut receipt = Map::new();
        receipt.insert("schema_version".to_owned(), json!(1));
        receipt.insert(
            "journal_sha256".to_owned(),
            Value::String(journal_digest(&receipt)),
        );
        let payload = json!({"receipt": receipt});
        let seal = digest_json(&payload);
        for schema in [json!(1), json!(1.0), json!(true)] {
            let bundle = json!({
                "schema_version": schema,
                "payload": &payload,
                "payload_sha256": &seal,
            });
            assert!(load_bundle(&json!(seal), &bundle).is_ok(), "{schema}");
        }
        let bundle = json!({
            "schema_version": 2,
            "payload": &payload,
            "payload_sha256": &seal,
        });
        assert_eq!(
            load_bundle(&json!(seal), &bundle).unwrap_err().message,
            REASON_BUNDLE_DIGEST_INVALID
        );
    }
}
