//! Secret-free AgentMesh shadow ledger events, ported from
//! `agentmesh_ledger.py`.
//!
//! The vault appends one of these events to the feedback-events ledger after a
//! dual run, and `agentmesh_weekly_summary.py` reads them back. This crate
//! builds the exact event Python builds and runs the same redaction guard, and
//! stops there: it never touches the ledger, the clock, the selector or the
//! network. The caller supplies `now_jst` and appends whatever this crate
//! returns, so the crate stays a pure function of its request.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// The ten ledger event kinds `agentmesh_ledger.py` accepts, in its order.
///
/// Membership is the contract: the builder coerces anything else to
/// [`SHADOW_SKIPPED_EVENT_KIND`] and the guard refuses it.
pub const AGENTMESH_EVENT_KINDS: [&str; 10] = [
    "agentmesh_shadow_match",
    "agentmesh_shadow_mismatch",
    "agentmesh_snapshot_identity_mismatch",
    "agentmesh_selector_failed",
    "agentmesh_artifact_invalid",
    "agentmesh_fallback_taken",
    "agentmesh_canary_mismatch_fallback",
    "agentmesh_python_selector_failed",
    "agentmesh_shadow_skipped",
    "agentmesh_ledger_write_failed",
];

/// The event kind an absent or unknown `event_kind` becomes.
pub const SHADOW_SKIPPED_EVENT_KIND: &str = "agentmesh_shadow_skipped";

/// Key substrings the ledger guard refuses, lowercased, in Python's order.
pub const FORBIDDEN_EVENT_KEY_NEEDLES: [&str; 6] = [
    "token",
    "authorization",
    "password",
    "api_key",
    "raw_snapshot",
    "sidecar_body",
];

/// Default `controller` when the caller does not name one.
pub const DEFAULT_CONTROLLER: &str = "backlog-promoter";
/// Default `run_source` when the caller does not name one.
pub const DEFAULT_RUN_SOURCE: &str = "autopilot";
/// Default `project_key` when the caller does not name one.
pub const DEFAULT_PROJECT_KEY: &str = "vault";

/// `feedback_version` written into every event.
const FEEDBACK_VERSION: i64 = 1;
/// `event_type` written into every event.
const EVENT_TYPE: &str = "agentmesh_shadow_observation";
/// `task_kind` written into every event.
const TASK_KIND: &str = "agentmesh_shadow";
/// `feedback_code` prefix: `backlog_promoter_<event_kind>`.
const FEEDBACK_CODE_PREFIX: &str = "backlog_promoter_";

// ---------------------------------------------------------------------------
// Python value semantics
// ---------------------------------------------------------------------------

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

/// A request field, treating JSON `null` as Python's `None`.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// `py_bool`: the spelling Python prints for a `bool`.
fn py_bool(flag: bool) -> &'static str {
    if flag {
        "True"
    } else {
        "False"
    }
}

/// Python `str(value)` for the values a precedence document carries.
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

/// Python `str(value)` where an absent key reads as `None`.
fn py_str_of(value: Option<&Value>) -> String {
    value.map(py_str).unwrap_or_else(|| "None".to_owned())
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
/// sorted); Python follows the producer's insertion order. No real precedence
/// document puts a container in a field the note renders.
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

/// Python `list(value or [])` for a candidate-key projection.
///
/// A string is iterated, so it splits into characters exactly as Python's
/// `list()` does. A mapping yields its keys. A truthy scalar raises
/// `TypeError` in Python; it is an `invalid_request` rejection here (see the
/// README's known boundaries).
fn py_list(value: Option<&Value>, label: &str) -> Result<Vec<Value>, OpsError> {
    let Some(value) = value.filter(|value| is_truthy(value)) else {
        return Ok(Vec::new());
    };
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(text
            .chars()
            .map(|ch| Value::String(ch.to_string()))
            .collect()),
        Value::Object(map) => Ok(map.keys().cloned().map(Value::String).collect()),
        _ => Err(OpsError::invalid_request(format!(
            "{label} is not iterable"
        ))),
    }
}

/// `precedence.get(key)`, i.e. JSON `null` for an absent key.
fn get_or_null(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).cloned().unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------
// The event kind registry
// ---------------------------------------------------------------------------

/// Is this one of the ten accepted event kinds?
pub fn is_event_kind(kind: &str) -> bool {
    AGENTMESH_EVENT_KINDS.contains(&kind)
}

/// The registry as a sorted list: `AGENTMESH_EVENT_KINDS` for the shadow
/// comparison.
pub fn event_kinds() -> Value {
    let mut kinds = AGENTMESH_EVENT_KINDS;
    kinds.sort_unstable();
    json!({ "event_kinds": kinds })
}

// ---------------------------------------------------------------------------
// build_agentmesh_shadow_event
// ---------------------------------------------------------------------------

/// The arguments `build_agentmesh_shadow_event` reads, named as Python names
/// them.
///
/// `now_jst` replaces the module's `now_jst()` call: the caller reads the clock
/// and passes the ISO string, so this crate never invents a timestamp.
#[derive(Debug, Clone)]
pub struct ShadowEventInputs<'a> {
    /// ISO-8601 timestamp the event's `ts` field carries.
    pub now_jst: &'a str,
    /// The `classify_shadow_outcome` document this event describes.
    pub precedence: &'a Map<String, Value>,
    /// `cfg_tag`, written as `toolchain_tag`.
    pub cfg_tag: &'a str,
    /// `cfg_commit`, written as `toolchain_commit_sha`.
    pub cfg_commit: &'a str,
    /// `cfg_target`, written as `toolchain_target`.
    pub cfg_target: &'a str,
    /// The release manifest digest the run was pinned to.
    pub release_manifest_sha256: &'a str,
    /// The shadow run result, or `None` when the dual run was not requested.
    pub shadow: Option<&'a Map<String, Value>>,
    /// Defaults to [`DEFAULT_CONTROLLER`].
    pub controller: Option<&'a str>,
    /// Defaults to [`DEFAULT_RUN_SOURCE`].
    pub run_source: Option<&'a str>,
    /// Defaults to [`DEFAULT_PROJECT_KEY`].
    pub project_key: Option<&'a str>,
}

/// `build_agentmesh_shadow_event()`: build the secret-free ledger event.
///
/// The shape follows the Python dict key for key: the ten fixed identity
/// fields, the precedence pass-through fields, the toolchain fields, both
/// candidate-key projections, `apply_both_forbidden: true`, and the
/// `shadow_*` block when a shadow result exists.
///
/// An `event_kind` outside [`AGENTMESH_EVENT_KINDS`] is coerced to
/// [`SHADOW_SKIPPED_EVENT_KIND`], and `shadow_error_class` is written only when
/// the shadow reported an error *and* a failure code exists — the raw stderr
/// and sidecar paths never become part of the event.
pub fn build_agentmesh_shadow_event(inputs: ShadowEventInputs<'_>) -> Result<Value, OpsError> {
    let precedence = inputs.precedence;

    let event_kind = match precedence
        .get("event_kind")
        .filter(|value| is_truthy(value))
    {
        Some(value) => py_str(value),
        None => SHADOW_SKIPPED_EVENT_KIND.to_owned(),
    };
    let event_kind = if is_event_kind(&event_kind) {
        event_kind
    } else {
        SHADOW_SKIPPED_EVENT_KIND.to_owned()
    };

    let failure_code = present(precedence.get("failure_code"));
    let result_type = if failure_code.is_none() {
        "shadow_ok"
    } else {
        "shadow_degraded"
    };
    let feedback_note = format!(
        "agentmesh shadow event_kind={event_kind} authority={} apply_authority={} \
         failure_code={} fallback_taken={}",
        py_str_of(precedence.get("authority_mode")),
        py_str_of(precedence.get("apply_authority")),
        match failure_code {
            Some(value) if is_truthy(value) => py_str(value),
            _ => "none".to_owned(),
        },
        py_bool(is_truthy_opt(precedence.get("fallback_taken"))),
    );

    let mut event = Map::new();
    event.insert("ts".to_owned(), Value::String(inputs.now_jst.to_owned()));
    event.insert("feedback_version".to_owned(), json!(FEEDBACK_VERSION));
    event.insert("event_type".to_owned(), json!(EVENT_TYPE));
    event.insert("event_kind".to_owned(), json!(event_kind));
    event.insert(
        "project_key".to_owned(),
        json!(inputs.project_key.unwrap_or(DEFAULT_PROJECT_KEY)),
    );
    event.insert(
        "controller".to_owned(),
        json!(inputs.controller.unwrap_or(DEFAULT_CONTROLLER)),
    );
    event.insert(
        "run_source".to_owned(),
        json!(inputs.run_source.unwrap_or(DEFAULT_RUN_SOURCE)),
    );
    event.insert("task_kind".to_owned(), json!(TASK_KIND));
    event.insert("result_type".to_owned(), json!(result_type));
    event.insert(
        "feedback_code".to_owned(),
        json!(format!("{FEEDBACK_CODE_PREFIX}{event_kind}")),
    );
    event.insert("feedback_note".to_owned(), json!(feedback_note));
    event.insert(
        "authority_mode".to_owned(),
        get_or_null(precedence, "authority_mode"),
    );
    event.insert(
        "apply_authority".to_owned(),
        get_or_null(precedence, "apply_authority"),
    );
    event.insert(
        "selection_source".to_owned(),
        get_or_null(precedence, "selection_source"),
    );
    event.insert(
        "failure_code".to_owned(),
        failure_code.cloned().unwrap_or(Value::Null),
    );
    event.insert(
        "detail_code".to_owned(),
        get_or_null(precedence, "detail_code"),
    );
    event.insert(
        "fallback_taken".to_owned(),
        Value::Bool(is_truthy_opt(precedence.get("fallback_taken"))),
    );
    event.insert(
        "compare_skipped".to_owned(),
        Value::Bool(is_truthy_opt(precedence.get("compare_skipped"))),
    );
    event.insert(
        "allow_apply".to_owned(),
        Value::Bool(is_truthy_opt(precedence.get("allow_apply"))),
    );
    event.insert("toolchain_tag".to_owned(), json!(inputs.cfg_tag));
    event.insert("toolchain_commit_sha".to_owned(), json!(inputs.cfg_commit));
    event.insert("toolchain_target".to_owned(), json!(inputs.cfg_target));
    event.insert(
        "release_manifest_sha256".to_owned(),
        json!(inputs.release_manifest_sha256),
    );
    event.insert(
        "python_snapshot_hash".to_owned(),
        get_or_null(precedence, "python_snapshot_hash"),
    );
    event.insert(
        "agentmesh_snapshot_hash".to_owned(),
        get_or_null(precedence, "agentmesh_snapshot_hash"),
    );
    event.insert(
        "python_candidate_keys".to_owned(),
        Value::Array(py_list(
            precedence.get("python_candidate_keys"),
            "precedence.python_candidate_keys",
        )?),
    );
    event.insert(
        "agentmesh_candidate_keys".to_owned(),
        Value::Array(py_list(
            precedence.get("agentmesh_candidate_keys"),
            "precedence.agentmesh_candidate_keys",
        )?),
    );
    event.insert("apply_both_forbidden".to_owned(), Value::Bool(true));

    if let Some(shadow) = inputs.shadow {
        event.insert("shadow_backend".to_owned(), get_or_null(shadow, "backend"));
        event.insert(
            "shadow_latency_ms".to_owned(),
            get_or_null(shadow, "latency_ms"),
        );
        event.insert(
            "shadow_ok".to_owned(),
            Value::Bool(is_truthy_opt(shadow.get("ok"))),
        );
        // Never persist raw stderr / sidecar paths — bounded error class only.
        if is_truthy_opt(shadow.get("error")) && failure_code.is_some_and(is_truthy) {
            event.insert(
                "shadow_error_class".to_owned(),
                failure_code.cloned().unwrap_or(Value::Null),
            );
        }
    }

    Ok(Value::Object(event))
}

// ---------------------------------------------------------------------------
// The ledger guard
// ---------------------------------------------------------------------------

/// The redaction guard from `append_agentmesh_shadow_event()`.
///
/// Returns the event the caller would append, unchanged, so a caller can build
/// → validate → append without the crate ever writing. It refuses a
/// `event_kind` outside [`AGENTMESH_EVENT_KINDS`] and any key whose lowercase
/// name contains a [`FORBIDDEN_EVENT_KEY_NEEDLES`] substring.
pub fn validate_ledger_event(event: &Map<String, Value>) -> Result<Value, OpsError> {
    let accepted = event
        .get("event_kind")
        .and_then(Value::as_str)
        .is_some_and(is_event_kind);
    if !accepted {
        return Err(OpsError::invalid_request(format!(
            "unknown agentmesh event_kind: {}",
            py_str_of(event.get("event_kind"))
        )));
    }
    for key in event.keys() {
        let lowered = key.to_lowercase();
        if FORBIDDEN_EVENT_KEY_NEEDLES
            .iter()
            .any(|needle| lowered.contains(needle))
        {
            return Err(OpsError::invalid_request(format!(
                "refusing ledger key `{key}`"
            )));
        }
    }
    Ok(Value::Object(event.clone()))
}

// ---------------------------------------------------------------------------
// stdio handler
// ---------------------------------------------------------------------------

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

fn optional_str<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OpsError> {
    match present(object.get(key)) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(Some)
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string"))),
    }
}

fn required_object<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    object
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an object")))
}

/// Handle one request document.
///
/// The request names its operation in `op`:
///
/// - `build_agentmesh_shadow_event` reads `now_jst`, `precedence`, `cfg_tag`,
///   `cfg_commit`, `cfg_target`, `release_manifest_sha256`, `shadow`,
///   `controller`, `run_source` and `project_key`, and returns the event;
/// - `validate_ledger_event` reads `event` and returns it when the guard
///   accepts it;
/// - `event_kinds` returns the registry as a sorted list.
///
/// Field names match the Python keyword arguments and dict keys, so a shadow
/// comparison is a plain JSON comparison.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "event_kinds" => Ok(event_kinds()),
        "build_agentmesh_shadow_event" => {
            let inputs = ShadowEventInputs {
                now_jst: required_str(object, "now_jst")?,
                precedence: required_object(object, "precedence")?,
                cfg_tag: required_str(object, "cfg_tag")?,
                cfg_commit: required_str(object, "cfg_commit")?,
                cfg_target: required_str(object, "cfg_target")?,
                release_manifest_sha256: required_str(object, "release_manifest_sha256")?,
                shadow: present(object.get("shadow"))
                    .map(|value| {
                        value.as_object().ok_or_else(|| {
                            OpsError::invalid_request("shadow must be an object or null")
                        })
                    })
                    .transpose()?,
                controller: optional_str(object, "controller")?,
                run_source: optional_str(object, "run_source")?,
                project_key: optional_str(object, "project_key")?,
            };
            build_agentmesh_shadow_event(inputs)
        }
        "validate_ledger_event" => {
            let event = required_object(object, "event")?;
            validate_ledger_event(event)
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn precedence(fields: Value) -> Map<String, Value> {
        fields.as_object().unwrap().clone()
    }

    fn inputs<'a>(precedence: &'a Map<String, Value>) -> ShadowEventInputs<'a> {
        ShadowEventInputs {
            now_jst: "2026-12-04T12:00:00+09:00",
            precedence,
            cfg_tag: "v0.0.0-synthetic",
            cfg_commit: "synthetic-cfg-commit",
            cfg_target: "synthetic-target",
            release_manifest_sha256: "synthetic-manifest-sha256",
            shadow: None,
            controller: None,
            run_source: None,
            project_key: None,
        }
    }

    #[test]
    fn registry_holds_exactly_ten_kinds() {
        assert_eq!(AGENTMESH_EVENT_KINDS.len(), 10);
        let mut sorted = AGENTMESH_EVENT_KINDS;
        sorted.sort_unstable();
        assert_eq!(event_kinds(), json!({ "event_kinds": sorted }));
        assert!(is_event_kind("agentmesh_ledger_write_failed"));
        assert!(!is_event_kind("agentmesh_unknown"));
    }

    #[test]
    fn truthiness_matches_python() {
        assert!(!is_truthy(&json!(null)));
        assert!(!is_truthy(&json!(false)));
        assert!(!is_truthy(&json!(0)));
        assert!(!is_truthy(&json!(0.0)));
        assert!(!is_truthy(&json!("")));
        assert!(!is_truthy(&json!([])));
        assert!(!is_truthy(&json!({})));
        assert!(is_truthy(&json!(true)));
        assert!(is_truthy(&json!(-1)));
        assert!(is_truthy(&json!("0")));
        assert!(is_truthy(&json!([0])));
        assert!(is_truthy(&json!({"k": null})));
    }

    #[test]
    fn py_str_matches_python_spelling() {
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(5)), "5");
        assert_eq!(py_str(&json!(5.0)), "5.0");
        assert_eq!(py_str(&json!("hash-a")), "hash-a");
        assert_eq!(py_str(&json!(["a", 1])), "['a', 1]");
        assert_eq!(py_str_of(None), "None");
        assert_eq!(py_str_of(Some(&json!("python"))), "python");
    }

    #[test]
    fn list_projection_follows_python() {
        assert_eq!(py_list(None, "x").unwrap(), Vec::<Value>::new());
        assert_eq!(py_list(Some(&json!([])), "x").unwrap(), Vec::<Value>::new());
        assert_eq!(
            py_list(Some(&json!(["AM-1"])), "x").unwrap(),
            vec![json!("AM-1")]
        );
        assert_eq!(
            py_list(Some(&json!("AB")), "x").unwrap(),
            vec![json!("A"), json!("B")]
        );
        assert_eq!(
            py_list(Some(&json!({"b": 1, "a": 2})), "x").unwrap(),
            vec![json!("a"), json!("b")]
        );
        assert!(py_list(Some(&json!(7)), "x").is_err());
    }

    #[test]
    fn builder_defaults_and_ts() {
        let precedence = precedence(json!({"event_kind": "agentmesh_shadow_match"}));
        let event = build_agentmesh_shadow_event(inputs(&precedence)).unwrap();
        assert_eq!(event["ts"], json!("2026-12-04T12:00:00+09:00"));
        assert_eq!(event["controller"], json!("backlog-promoter"));
        assert_eq!(event["run_source"], json!("autopilot"));
        assert_eq!(event["project_key"], json!("vault"));
        assert_eq!(event["result_type"], json!("shadow_ok"));
        assert_eq!(
            event["feedback_code"],
            json!("backlog_promoter_agentmesh_shadow_match")
        );
        assert_eq!(event["apply_both_forbidden"], json!(true));
        assert!(event.get("shadow_backend").is_none());
    }

    #[test]
    fn builder_coerces_an_unknown_event_kind() {
        let precedence = precedence(json!({"event_kind": "agentmesh_nope", "failure_code": null}));
        let event = build_agentmesh_shadow_event(inputs(&precedence)).unwrap();
        assert_eq!(event["event_kind"], json!(SHADOW_SKIPPED_EVENT_KIND));
        assert_eq!(
            event["feedback_code"],
            json!("backlog_promoter_agentmesh_shadow_skipped")
        );
    }

    #[test]
    fn guard_refuses_secret_keys_and_unknown_kinds() {
        let mut event = Map::new();
        event.insert("event_kind".to_owned(), json!("agentmesh_shadow_match"));
        assert!(validate_ledger_event(&event).is_ok());

        event.insert("api_token".to_owned(), json!("redacted"));
        let err = validate_ledger_event(&event).unwrap_err();
        assert!(err
            .to_json()
            .to_string()
            .contains("refusing ledger key `api_token`"));

        let mut unknown = Map::new();
        unknown.insert("event_kind".to_owned(), json!("agentmesh_nope"));
        let err = validate_ledger_event(&unknown).unwrap_err();
        assert!(err
            .to_json()
            .to_string()
            .contains("unknown agentmesh event_kind: agentmesh_nope"));

        let mut absent = Map::new();
        let err = validate_ledger_event(&absent).unwrap_err();
        assert!(err.to_json().to_string().contains("event_kind: None"));
        absent.insert("event_kind".to_owned(), json!(5));
        assert!(validate_ledger_event(&absent).is_err());
    }

    #[test]
    fn round_trip_check_rejects_a_bad_request() {
        assert!(handle(json!(["not", "an", "object"])).is_err());
        assert!(handle(json!({"op": 5})).is_err());
        assert!(handle(json!({"op": "nope"})).is_err());
        assert!(handle(json!({"op": "build_agentmesh_shadow_event"})).is_err());
        assert!(handle(json!({
            "op": "build_agentmesh_shadow_event",
            "now_jst": "2026-12-04T12:00:00+09:00",
            "precedence": [],
        }))
        .is_err());
        assert!(handle(json!({"op": "validate_ledger_event", "event": []})).is_err());
    }
}
