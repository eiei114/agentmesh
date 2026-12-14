//! Dual-run mismatch/failure precedence for AgentMesh, ported from
//! `agentmesh_shadow_precedence.py`.
//!
//! This crate is the decision core of the Python-vs-AgentMesh dual run. It says
//! which candidate set may be applied and why, and it is the reason a shadow
//! mismatch can never double-apply. Nothing here runs a subprocess, calls
//! Multica, reads a snapshot or writes a ledger event: the request carries both
//! compact documents, the shadow result, the compare result and the apply
//! payload exactly as the Python functions receive them. Python stays the apply
//! authority; every side effect stays in the vault wrapper and in
//! `agentmesh_ledger.py`, which is a separate slice.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

// Failure codes from the dogfooding plan (operator map).
/// The snapshot could not be captured.
pub const FAILURE_SNAPSHOT_CAPTURE: &str = "snapshot_capture_failed";
/// The Python selector itself failed, so no candidate set exists.
pub const FAILURE_PYTHON_SELECTOR: &str = "python_selector_failed";
/// An artefact the run depends on is invalid.
pub const FAILURE_ARTIFACT_INVALID: &str = "agentmesh_artifact_invalid";
/// The AgentMesh selector failed.
pub const FAILURE_AGENTMESH_SELECTOR: &str = "agentmesh_selector_failed";
/// The two compact documents disagree.
pub const FAILURE_SHADOW_MISMATCH: &str = "shadow_mismatch";
/// The two runs consumed different snapshots, so a compare proves nothing.
pub const FAILURE_SNAPSHOT_IDENTITY: &str = "snapshot_identity_mismatch";
/// The ledger event could not be written.
pub const FAILURE_LEDGER_WRITE: &str = "ledger_write_failed";

/// Python's `SHADOW_NONBLOCKING_FOR_PYTHON_APPLY` frozenset.
///
/// Under python/shadow authority these never block the Python apply path
/// (unless Python itself failed). Membership is the whole contract; order means
/// nothing.
pub const SHADOW_NONBLOCKING_FOR_PYTHON_APPLY: [&str; 5] = [
    FAILURE_ARTIFACT_INVALID,
    FAILURE_AGENTMESH_SELECTOR,
    FAILURE_SHADOW_MISMATCH,
    FAILURE_SNAPSHOT_IDENTITY,
    FAILURE_LEDGER_WRITE,
];

/// Python's `AGENTMESH_APPLY_BLOCKERS` frozenset.
///
/// A canary/agentmesh-sourced apply needs an exact match and no blocking
/// failure.
pub const AGENTMESH_APPLY_BLOCKERS: [&str; 7] = [
    FAILURE_SNAPSHOT_CAPTURE,
    FAILURE_PYTHON_SELECTOR,
    FAILURE_ARTIFACT_INVALID,
    FAILURE_AGENTMESH_SELECTOR,
    FAILURE_SHADOW_MISMATCH,
    FAILURE_SNAPSHOT_IDENTITY,
    FAILURE_LEDGER_WRITE,
];

/// Substrings that turn a shadow error into an artefact-invalid failure.
///
/// Matched case-insensitively, in Python's order. A match means the failure is
/// about a shipped artefact (manifest, digest, toolchain), not about the
/// shadow selector.
const ARTIFACT_INVALID_NEEDLES: [&str; 8] = [
    "release-manifest",
    "digest",
    "sha256",
    "pin",
    "protocol",
    "hash mismatch",
    "already exists",
    "toolchain",
];

/// Maximum number of characters kept in `detail_code`.
const DETAIL_CODE_LIMIT: usize = 80;

// ---------------------------------------------------------------------------
// Python value semantics
// ---------------------------------------------------------------------------

fn field<'a>(map: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    map.and_then(|map| map.get(key))
}

/// A request field, treating JSON `null` as Python's `None`.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// Python truthiness.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn is_truthy_opt(value: Option<&Value>) -> bool {
    value.is_some_and(is_truthy)
}

/// Python `value or {}` for the mappings this contract carries.
///
/// A falsy value reads as an empty mapping. A truthy non-object would raise
/// `AttributeError` in Python; it reads as an empty mapping here (see the
/// README's known boundaries).
fn mapping_or_empty(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value
        .and_then(Value::as_object)
        .filter(|map| !map.is_empty())
}

/// Python `str(value)` for the values a compact document or payload carries.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => py_number_text(number),
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python `str(value or fallback)`.
fn py_str_or(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(value) if is_truthy(value) => py_str(value),
        _ => fallback.to_owned(),
    }
}

/// Python `str(number)`: integers keep their spelling, integral floats keep
/// their `.0`.
fn py_number_text(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    match number.as_f64() {
        Some(value) if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e16 => {
            format!("{value:.1}")
        }
        Some(value) => value.to_string(),
        None => number.to_string(),
    }
}

/// Python `repr(value)` for arrays and objects.
///
/// Object members follow this crate's key order (serde_json's default map is
/// sorted); Python follows the producer's insertion order.
fn py_repr(value: &Value) -> String {
    match value {
        Value::String(text) => py_quote(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, item)| format!("{}: {}", py_quote(key), py_repr(item)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => py_str(other),
    }
}

/// Python `repr(str)`: single quotes unless that needs escaping and `"` does not.
fn py_quote(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\'' if quote == '\'' => out.push_str("\\'"),
            '"' if quote == '"' => out.push_str("\\\""),
            ch if (ch as u32) < 0x20 || ('\u{7f}'..='\u{a0}').contains(&ch) => {
                out.push_str(&format!("\\x{:02x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

/// Python `int(value or 0)` for the shapes a compare result carries.
fn py_int(value: Option<&Value>, label: &str) -> Result<i128, OpsError> {
    let Some(value) = value.filter(|value| is_truthy(value)) else {
        return Ok(0);
    };
    match value {
        Value::Bool(flag) => Ok(i128::from(*flag)),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(i128::from(value))
            } else if let Some(value) = number.as_u64() {
                Ok(i128::from(value))
            } else {
                number
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| value.trunc() as i128)
                    .ok_or_else(|| OpsError::invalid_request(format!("{label} is not an integer")))
            }
        }
        Value::String(text) => py_int_text(text)
            .ok_or_else(|| OpsError::invalid_request(format!("{label} is not an integer"))),
        _ => Err(OpsError::invalid_request(format!(
            "{label} is not an integer"
        ))),
    }
}

/// Python `int(text)` in base 10: surrounding whitespace, one sign and single
/// inner underscores are allowed.
fn py_int_text(text: &str) -> Option<i128> {
    let trimmed =
        text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch));
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut saw_digit = false;
    let mut previous_was_digit = false;
    for character in digits.chars() {
        if character == '_' {
            if !previous_was_digit {
                return None;
            }
            previous_was_digit = false;
            continue;
        }
        let digit = character.to_digit(10)?;
        value = value.checked_mul(10)?.checked_add(i128::from(digit))?;
        saw_digit = true;
        previous_was_digit = true;
    }
    if !saw_digit || !previous_was_digit {
        return None;
    }
    Some(if negative { -value } else { value })
}

// ---------------------------------------------------------------------------
// Private helpers shared by both operations
// ---------------------------------------------------------------------------

/// `_hash_of(compact)`: `run_context.consumed_snapshot_hash` as text, or `None`.
fn hash_of(compact: Option<&Value>) -> Option<String> {
    let compact = compact.and_then(Value::as_object)?;
    let run_context = mapping_or_empty(compact.get("run_context"));
    field(run_context, "consumed_snapshot_hash")
        .filter(|value| is_truthy(value))
        .map(py_str)
}

/// `_candidate_keys(compact)`: the truthy `issue_key` of every candidate row.
fn candidate_keys(compact: Option<&Value>) -> Vec<String> {
    candidate_rows(compact, "promotion_candidates")
        .into_iter()
        .filter_map(|row| {
            row.get("issue_key")
                .filter(|key| is_truthy(key))
                .map(py_str)
        })
        .collect()
}

/// The object rows of one candidate list; a non-array reads as no rows.
fn candidate_rows<'a>(document: Option<&'a Value>, key: &str) -> Vec<&'a Map<String, Value>> {
    document
        .and_then(Value::as_object)
        .and_then(|map| map.get(key))
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

/// `_artifact_invalid_error(error)`: does the shadow error name an artefact?
fn artifact_invalid_error(error: &str) -> bool {
    if error.is_empty() {
        return false;
    }
    let text = error.to_lowercase();
    ARTIFACT_INVALID_NEEDLES
        .iter()
        .any(|needle| text.contains(needle))
}

/// `(err[:80] or "shadow_failed").replace("\n", " ")`.
///
/// The slice happens first, so only newlines inside the first 80 characters
/// become spaces and `\r` is untouched.
fn detail_code_of(error: &str) -> String {
    let head: String = error.chars().take(DETAIL_CODE_LIMIT).collect();
    let head = if head.is_empty() {
        "shadow_failed".to_owned()
    } else {
        head
    };
    head.replace('\n', " ")
}

// ---------------------------------------------------------------------------
// classify_shadow_outcome
// ---------------------------------------------------------------------------

/// `classify_shadow_outcome()`: classify one dual-run outcome.
///
/// Arguments follow the Python keyword order: `authority_mode`,
/// `python_compact`, `python_ok`, `shadow`, `compare`. A JSON `null` is Python's
/// `None`; an empty object stays distinct from `None`, exactly as in Python,
/// because `shadow is None` and `shadow or {}` are different branches.
///
/// Returns secret-free decision fields and never recommends applying both
/// candidate sets: `apply_both_forbidden` is always `true`.
pub fn classify_shadow_outcome(
    authority_mode: Option<&Value>,
    python_compact: Option<&Value>,
    python_ok: Option<&Value>,
    shadow: Option<&Value>,
    compare: Option<&Value>,
) -> Result<Value, OpsError> {
    let python_compact = present(python_compact);
    let shadow = present(shadow);
    let compare = present(compare);

    // Any value outside the four modes — including an absent or non-string one —
    // is coerced to `python`.
    let mode = match authority_mode.and_then(Value::as_str) {
        Some("canary") => "canary",
        Some("agentmesh") => "agentmesh",
        Some("shadow") => "shadow",
        _ => "python",
    };
    let python_ok = is_truthy_opt(python_ok);

    let py_hash = hash_of(python_compact);
    let shadow_compact = shadow
        .filter(|value| is_truthy(value))
        .and_then(|value| field(value.as_object(), "compact"));
    let am_hash = hash_of(shadow_compact);
    let shadow_ok = shadow.is_some_and(|value| {
        is_truthy(value)
            && value.as_object().is_some_and(|map| {
                is_truthy_opt(map.get("ok")) && map.get("compact").is_some_and(Value::is_object)
            })
    });

    let mut failure_code: Option<&'static str> = None;
    let mut event_kind = "agentmesh_shadow_match";
    let mut compare_skipped = false;
    let mut fallback_taken = false;
    let mut detail_code: Option<String> = None;

    if !python_ok || python_compact.is_none() {
        failure_code = Some(FAILURE_PYTHON_SELECTOR);
        event_kind = "agentmesh_python_selector_failed";
        compare_skipped = true;
    } else if shadow.is_none() {
        // The dual run was not requested.
        event_kind = "agentmesh_shadow_skipped";
        compare_skipped = true;
    } else if !shadow_ok {
        let error = shadow
            .and_then(|value| field(value.as_object(), "error"))
            .filter(|value| is_truthy(value))
            .map(py_str)
            .unwrap_or_default();
        if artifact_invalid_error(&error) {
            failure_code = Some(FAILURE_ARTIFACT_INVALID);
            event_kind = "agentmesh_artifact_invalid";
        } else {
            failure_code = Some(FAILURE_AGENTMESH_SELECTOR);
            event_kind = "agentmesh_selector_failed";
        }
        detail_code = Some(detail_code_of(&error));
        compare_skipped = true;
        // Python: `mode in {"canary", "agentmesh", "shadow", "python"}`, i.e.
        // every mode `mode` can hold.
        fallback_taken = true;
    } else if py_hash
        .as_ref()
        .zip(am_hash.as_ref())
        .is_some_and(|(python_hash, agentmesh_hash)| python_hash != agentmesh_hash)
    {
        failure_code = Some(FAILURE_SNAPSHOT_IDENTITY);
        event_kind = "agentmesh_snapshot_identity_mismatch";
        compare_skipped = true;
        fallback_taken = true;
    } else if compare.is_none() {
        failure_code = Some(FAILURE_AGENTMESH_SELECTOR);
        event_kind = "agentmesh_selector_failed";
        detail_code = Some("compare_missing".to_owned());
        compare_skipped = true;
        fallback_taken = true;
    } else if !compare
        .and_then(|value| field(value.as_object(), "ok"))
        .is_some_and(is_truthy)
    {
        failure_code = Some(FAILURE_SHADOW_MISMATCH);
        event_kind = "agentmesh_shadow_mismatch";
        let mismatch_count = py_int(
            compare.and_then(|value| field(value.as_object(), "mismatch_count")),
            "compare.mismatch_count",
        )?;
        detail_code = Some(format!("mismatch_count={mismatch_count}"));
        fallback_taken = true;
    }

    // Apply authority: the Wave 3 default is python; an AgentMesh apply happens
    // only on an exact canary/agentmesh match.
    let mut apply_authority = "python";
    let mut allow_apply = false;
    let mut selection_source = "python";
    let mut forbid_apply = false;

    if !python_ok || python_compact.is_none() {
        apply_authority = "none";
        selection_source = "none";
        forbid_apply = true;
    } else if matches!(mode, "python" | "shadow") {
        // Shadow failures never block the Python apply path.
        allow_apply = true;
    } else {
        // canary or agentmesh
        if failure_code.is_none() {
            apply_authority = "agentmesh";
            selection_source = "agentmesh";
            allow_apply = true;
        } else {
            // Deterministic fallback to the Python authority path; the AgentMesh
            // set is never applied.
            allow_apply = true;
            fallback_taken = true;
            if failure_code == Some(FAILURE_SHADOW_MISMATCH) {
                event_kind = "agentmesh_canary_mismatch_fallback";
            } else if matches!(
                failure_code,
                Some(FAILURE_AGENTMESH_SELECTOR | FAILURE_ARTIFACT_INVALID)
            ) {
                event_kind = "agentmesh_fallback_taken";
            }
        }
    }

    Ok(json!({
        "authority_mode": mode,
        "failure_code": failure_code,
        "event_kind": event_kind,
        "detail_code": detail_code,
        "compare_skipped": compare_skipped,
        "fallback_taken": fallback_taken,
        "apply_authority": apply_authority,
        "selection_source": selection_source,
        "allow_apply": allow_apply,
        "forbid_apply": forbid_apply,
        "python_snapshot_hash": py_hash,
        "agentmesh_snapshot_hash": am_hash,
        "python_candidate_keys": candidate_keys(python_compact),
        "agentmesh_candidate_keys": candidate_keys(shadow_compact),
        // Explicit: never apply both sets.
        "apply_both_forbidden": true,
    }))
}

// ---------------------------------------------------------------------------
// resolve_apply_candidate_set
// ---------------------------------------------------------------------------

/// `resolve_apply_candidate_set()`: pick exactly one candidate set for apply.
///
/// `agentmesh_promotion_candidates` is honoured only when `apply_authority` is
/// `agentmesh`, the mode is `canary`/`agentmesh`, and no blocking failure code
/// is present. The result always carries `apply_both_forbidden: true`.
pub fn resolve_apply_candidate_set(payload: &Value) -> Value {
    let payload_map = payload.as_object();
    let run_context = mapping_or_empty(field(payload_map, "run_context"));

    let authority_mode = py_str_or(field(run_context, "authority_mode"), "python");
    let apply_authority = py_str_or(field(run_context, "apply_authority"), "python");
    let failure_code = field(run_context, "failure_code");
    let forbid_apply = is_truthy_opt(field(run_context, "forbid_apply"));

    let python_candidates = rows_of(field(payload_map, "promotion_candidates"));
    let agentmesh_candidates = rows_of(field(payload_map, "agentmesh_promotion_candidates"));
    let discarded_agentmesh_count = agentmesh_candidates.len();

    let mut blocked_reason: Option<String> = None;
    let (source, chosen): (&str, Vec<Value>) = if forbid_apply {
        blocked_reason = Some("forbid_apply".to_owned());
        ("none", Vec::new())
    } else if apply_authority == "dual" || is_truthy_opt(field(run_context, "apply_both")) {
        blocked_reason = Some("double_apply_forbidden".to_owned());
        ("none", Vec::new())
    } else if apply_authority == "agentmesh"
        && matches!(authority_mode.as_str(), "canary" | "agentmesh")
    {
        if failure_code.is_some_and(is_apply_blocker) {
            // Fall back to the Python set — still one set only.
            blocked_reason = Some(format!(
                "agentmesh_blocked:{}",
                failure_code.map(py_str).unwrap_or_default()
            ));
            ("python_fallback", python_candidates)
        } else if agentmesh_candidates.is_empty() {
            ("python_fallback", python_candidates)
        } else {
            ("agentmesh", agentmesh_candidates)
        }
    } else {
        // python / shadow / default: Python candidates only; the AgentMesh list
        // is ignored and counted.
        if !agentmesh_candidates.is_empty() {
            blocked_reason = Some("ignored_agentmesh_candidates_under_python_authority".to_owned());
        }
        ("python", python_candidates)
    };

    // The age-boost actions come from the authoritative payload only (the Python
    // payload in Wave 3) and are dropped when nothing may be applied.
    let age_boost = if source == "none" {
        Vec::new()
    } else {
        rows_of(field(payload_map, "age_boost_actions"))
    };

    json!({
        "promotion_candidates": chosen,
        "age_boost_actions": age_boost,
        "selection_source": source,
        "blocked_reason": blocked_reason,
        "apply_both_forbidden": true,
        "discarded_agentmesh_count": if matches!(source, "python" | "python_fallback" | "none") {
            discarded_agentmesh_count
        } else {
            0
        },
    })
}

/// Does this failure code block an AgentMesh-sourced apply?
fn is_apply_blocker(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|code| AGENTMESH_APPLY_BLOCKERS.contains(&code))
}

/// The object rows of one payload list, cloned; a non-array reads as no rows.
fn rows_of(value: Option<&Value>) -> Vec<Value> {
    value
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter(|row| row.is_object()).cloned().collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// stdio handler
// ---------------------------------------------------------------------------

/// Handle one request document.
///
/// The request names its operation in `op`:
///
/// - `classify_shadow_outcome` reads `authority_mode`, `python_compact`,
///   `python_ok`, `shadow` and `compare`;
/// - `resolve_apply_candidate_set` reads `payload`.
///
/// Field names match the Python arguments and dict keys, so a shadow comparison
/// is a plain JSON comparison.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "classify_shadow_outcome" => classify_shadow_outcome(
            present(object.get("authority_mode")),
            present(object.get("python_compact")),
            present(object.get("python_ok")),
            present(object.get("shadow")),
            present(object.get("compare")),
        ),
        "resolve_apply_candidate_set" => {
            let payload = object
                .get("payload")
                .filter(|value| value.is_object())
                .ok_or_else(|| OpsError::invalid_request("payload must be an object"))?;
            Ok(resolve_apply_candidate_set(payload))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_needles_match_case_insensitively() {
        assert!(artifact_invalid_error("Release-Manifest missing"));
        assert!(artifact_invalid_error("digest does not match"));
        assert!(artifact_invalid_error("sha256"));
        assert!(artifact_invalid_error("pin mismatch"));
        assert!(artifact_invalid_error("protocol version"));
        assert!(artifact_invalid_error("hash mismatch"));
        assert!(artifact_invalid_error("already exists"));
        assert!(artifact_invalid_error("toolchain missing"));
        assert!(!artifact_invalid_error("plugin crashed"));
        assert!(!artifact_invalid_error(""));
    }

    #[test]
    fn detail_code_truncates_then_replaces_newlines() {
        let long = format!("{}\n{}", "a".repeat(10), "b".repeat(100));
        let detail = detail_code_of(&long);
        assert_eq!(detail.chars().count(), 80);
        assert!(detail.starts_with(&format!("{} ", "a".repeat(10))));
        assert!(!detail.contains('\n'));

        // A newline past the limit survives: the slice happens first.
        let late_newline = format!("{}{}", "c".repeat(100), "\n");
        assert_eq!(detail_code_of(&late_newline), "c".repeat(80));

        // A carriage return is not an `\n` and is kept.
        assert_eq!(detail_code_of("a\r\nb"), "a\r b");
        assert_eq!(detail_code_of(""), "shadow_failed");
    }

    #[test]
    fn integer_text_follows_python() {
        assert_eq!(py_int_text(" 42 "), Some(42));
        assert_eq!(py_int_text("+42"), Some(42));
        assert_eq!(py_int_text("-7"), Some(-7));
        assert_eq!(py_int_text("1_0"), Some(10));
        assert_eq!(py_int_text("_1"), None);
        assert_eq!(py_int_text("1_"), None);
        assert_eq!(py_int_text("1__0"), None);
        assert_eq!(py_int_text("4.7"), None);
        assert_eq!(py_int_text(""), None);
    }

    #[test]
    fn integer_conversion_matches_python_or_rejects() {
        assert_eq!(py_int(None, "x").unwrap(), 0);
        assert_eq!(py_int(Some(&json!(null)), "x").unwrap(), 0);
        assert_eq!(py_int(Some(&json!(0)), "x").unwrap(), 0);
        assert_eq!(py_int(Some(&json!("")), "x").unwrap(), 0);
        assert_eq!(py_int(Some(&json!(true)), "x").unwrap(), 1);
        assert_eq!(py_int(Some(&json!(7)), "x").unwrap(), 7);
        assert_eq!(py_int(Some(&json!(-3.9)), "x").unwrap(), -3);
        assert_eq!(py_int(Some(&json!(" 12 ")), "x").unwrap(), 12);
        assert!(py_int(Some(&json!("3.0")), "x").is_err());
        assert!(py_int(Some(&json!([5])), "x").is_err());
    }

    #[test]
    fn py_str_matches_python_spelling() {
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(5)), "5");
        assert_eq!(py_str(&json!(5.0)), "5.0");
        assert_eq!(py_str(&json!("hash-a")), "hash-a");
        assert_eq!(py_str(&json!(["a", 1])), "['a', 1]");
        assert_eq!(py_str(&json!({"b": 1, "a": "x"})), "{'a': 'x', 'b': 1}");
        assert_eq!(py_str(&json!({"k": "it's"})), "{'k': \"it's\"}");
    }

    #[test]
    fn round_trip_check_rejects_a_bad_request() {
        assert!(handle(json!(["not", "an", "object"])).is_err());
        assert!(handle(json!({"op": 5})).is_err());
        assert!(handle(json!({"op": "nope"})).is_err());
        assert!(handle(json!({"op": "resolve_apply_candidate_set", "payload": []})).is_err());
    }
}
