//! Provider capacity circuit breaker core, ported from the vault's
//! `provider_capacity_circuit_breaker_common.py`.
//!
//! The crate is the in-memory policy state machine only. State-file load/save,
//! Multica observation extraction, `reconcile_provider_capacity_in_progress`
//! and `main` stay in Python. Nothing here reads a file, runs a command or
//! touches the network. See `README.md` for the request shapes.

pub mod timestamp;

use agentmesh_ops_kit::OpsError;
use agentmesh_ops_schedule_collision::normalize_runtime_lane;
use serde_json::{json, Map, Value};

use timestamp::{parse_dt, Instant};

pub const STATE_REL_PATH: &str =
    "4_Project/Multica-Agent-Strategy/Data/provider-capacity-circuit-breaker.json";
pub const SCHEMA_VERSION: i64 = 1;
pub const CONSECUTIVE_FAILURE_THRESHOLD: i64 = 2;
pub const DEFAULT_COOLDOWN_MINUTES: i64 = 60;
pub const QUOTA_COOLDOWN_MINUTES: i64 = 180;
pub const CIRCUIT_FAILURE_CODES: [&str; 2] = ["provider_capacity", "pi_boot"];
pub const TERMINAL_RUN_STATUSES: [&str; 4] = ["failed", "error", "cancelled", "canceled"];

/// `FALLBACK_BY_AGENT`: agent name, fallback agent (if any) and reroute reason.
pub const FALLBACK_BY_AGENT: [(&str, Option<&str>, &str); 7] = [
    (
        "Pi GLM Builder",
        Some("Cursor Composer Builder"),
        "provider_capacity_circuit_breaker:pi_glm_builder_cooldown_guard",
    ),
    (
        "Pi Ace",
        Some("Pi Spark Scout"),
        "provider_capacity_circuit_breaker:glm_spillover_lane",
    ),
    (
        "Pi Ace Air",
        Some("Pi Spark Scout"),
        "provider_capacity_circuit_breaker:glm_spillover_lane",
    ),
    (
        "Pi Ace Balanced",
        Some("Pi Spark Scout"),
        "provider_capacity_circuit_breaker:glm_spillover_lane",
    ),
    (
        "Pi Ace Turbo",
        Some("Pi Spark Scout"),
        "provider_capacity_circuit_breaker:glm_spillover_lane",
    ),
    (
        "Cursor Composer Builder",
        None,
        "provider_capacity_circuit_breaker:cursor_no_automatic_fallback",
    ),
    (
        "Cursor Patch Runner",
        Some("Codex Spark Patch Runner"),
        "provider_capacity_circuit_breaker:cursor_to_spark_fallback",
    ),
];

const DEFAULT_FALLBACK: (Option<&str>, &str) = (
    Some("Pi Spark Router"),
    "provider_capacity_circuit_breaker:default_spark_fallback",
);

type Fallback = (Option<&'static str>, &'static str);

fn failed(message: impl Into<String>) -> OpsError {
    OpsError::failed(message)
}

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

// ---------------------------------------------------------------------------
// Python value semantics
// ---------------------------------------------------------------------------

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => {
            number.as_i64().is_some_and(|n| n != 0)
                || number.as_u64().is_some_and(|n| n != 0)
                || number.as_f64().is_some_and(|n| n != 0.0)
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `int(value or 0)`. Numbers, booleans and decimal strings convert; a value
/// Python's `int()` would reject (or one beyond 64 bits) is a `failed` error.
fn int_or_zero(value: Option<&Value>) -> Result<i64, OpsError> {
    let Some(value) = value else { return Ok(0) };
    if !truthy(value) {
        return Ok(0);
    }
    match value {
        Value::Bool(_) => Ok(1),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                return Ok(int);
            }
            match number.as_f64() {
                // `as` truncates toward zero like Python's `int(float)`.
                #[allow(clippy::cast_possible_truncation)]
                Some(float) if float.is_finite() && float.abs() < 9.0e18 => Ok(float as i64),
                _ => Err(failed("cannot convert a number to an integer")),
            }
        }
        Value::String(text) => parse_py_int(text),
        _ => Err(failed("cannot convert a value to an integer")),
    }
}

/// Python `int(str)` for ASCII input: optional sign, digits with single
/// underscores between them, surrounding whitespace ignored.
fn parse_py_int(text: &str) -> Result<i64, OpsError> {
    let trimmed = py_strip(text);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let bytes = digits.as_bytes();
    let well_formed = !bytes.is_empty()
        && bytes[0].is_ascii_digit()
        && bytes[bytes.len() - 1].is_ascii_digit()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b'_')
        && !digits.contains("__");
    if !well_formed {
        return Err(failed("invalid literal for int()"));
    }
    let cleaned: String = digits.chars().filter(|c| *c != '_').collect();
    let magnitude: i64 = cleaned
        .parse()
        .map_err(|_| failed("integer out of range"))?;
    Ok(if negative { -magnitude } else { magnitude })
}

/// Characters `str.strip()` treats as whitespace.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

// ---------------------------------------------------------------------------
// Request field helpers
// ---------------------------------------------------------------------------

fn object_of(request: &Value) -> Result<&Map<String, Value>, OpsError> {
    request
        .as_object()
        .ok_or_else(|| invalid("request must be a JSON object"))
}

fn required_string<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    request
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{key} must be a string")))
}

fn optional_string<'a>(
    request: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OpsError> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(invalid(format!("{key} must be a string or null"))),
    }
}

fn request_now(request: &Map<String, Value>) -> Result<Instant, OpsError> {
    parse_dt(required_string(request, "now")?)
        .ok_or_else(|| invalid("now must be an ISO 8601 timestamp"))
}

fn request_state(request: &Map<String, Value>) -> Result<Value, OpsError> {
    match request.get("state") {
        Some(state @ Value::Object(_)) => Ok(state.clone()),
        _ => Err(invalid("state must be an object")),
    }
}

// ---------------------------------------------------------------------------
// The state machine
// ---------------------------------------------------------------------------

/// `state_path`: the state file under `vault_root`, `/`-separated.
///
/// Python's `Path(vault_root) / STATE_REL_PATH` normalizes empty and `.`
/// components away; backslashes are not separators here.
pub fn state_path(vault_root: &str) -> String {
    let absolute = vault_root.starts_with('/');
    let parts: Vec<&str> = vault_root
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let mut path = String::new();
    if absolute {
        path.push('/');
    }
    for part in parts {
        path.push_str(part);
        path.push('/');
    }
    path.push_str(STATE_REL_PATH);
    path
}

/// `empty_state`.
pub fn empty_state() -> Value {
    json!({ "schema_version": SCHEMA_VERSION, "lanes": {} })
}

/// `lane_key`: `<normalized agent>::<provider/model | provider | model | unknown>`.
pub fn lane_key(
    agent_name: Option<&str>,
    model_provider: Option<&str>,
    model_name: Option<&str>,
) -> String {
    let agent_slug = normalize_runtime_lane(agent_name);
    let provider = py_strip(model_provider.unwrap_or(""));
    let model = py_strip(model_name.unwrap_or(""));
    let model_part = match (provider.is_empty(), model.is_empty()) {
        (false, false) => format!("{provider}/{model}"),
        (false, true) => provider.to_owned(),
        (true, false) => model.to_owned(),
        (true, true) => "unknown".to_owned(),
    };
    format!("{agent_slug}::{model_part}")
}

/// `cooldown_minutes_for`.
pub fn cooldown_minutes_for(failure_code: &str) -> i64 {
    if failure_code == "provider_capacity" {
        QUOTA_COOLDOWN_MINUTES
    } else {
        DEFAULT_COOLDOWN_MINUTES
    }
}

fn fallback_entry(name: &str) -> Option<Fallback> {
    FALLBACK_BY_AGENT
        .iter()
        .find(|(agent, _, _)| *agent == name)
        .map(|(_, target, reason)| (*target, *reason))
}

/// `fallback_for_agent`: exact lookup, then a lowercase substring fallback.
/// The failure code is accepted and ignored, as in Python.
pub fn fallback_for_agent(agent_name: Option<&str>) -> Fallback {
    let name = py_strip(agent_name.unwrap_or(""));
    if let Some(entry) = fallback_entry(name) {
        return entry;
    }
    let lowered = name.to_lowercase();
    let pick = |agent: &str| fallback_entry(agent).unwrap_or(DEFAULT_FALLBACK);
    if lowered.contains("glm builder") {
        return pick("Pi GLM Builder");
    }
    if lowered.contains("glm") || lowered.contains("ace") {
        return pick("Pi Ace");
    }
    if lowered.contains("cursor") {
        return pick("Cursor Composer Builder");
    }
    DEFAULT_FALLBACK
}

/// `state.setdefault("lanes", {})` and `_lane_record`: the mutable record for a
/// lane, replacing a stored non-object with `{}`.
fn lane_record<'a>(
    state: &'a mut Value,
    lane: &str,
) -> Result<&'a mut Map<String, Value>, OpsError> {
    let state = state
        .as_object_mut()
        .ok_or_else(|| failed("state must be an object"))?;
    let lanes = state
        .entry("lanes")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| failed("state lanes must be an object"))?;
    let record = lanes
        .entry(lane.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !record.is_object() {
        *record = Value::Object(Map::new());
    }
    record
        .as_object_mut()
        .ok_or_else(|| failed("lane record must be an object"))
}

/// `(state.get("lanes") or {}).get(lane) or {}`.
fn stored_record(state: &Value, lane: &str) -> Result<Map<String, Value>, OpsError> {
    let state = state
        .as_object()
        .ok_or_else(|| failed("state must be an object"))?;
    let record = match state.get("lanes") {
        None => None,
        Some(lanes) if !truthy(lanes) => None,
        Some(Value::Object(lanes)) => lanes.get(lane),
        Some(_) => return Err(failed("state lanes must be an object")),
    };
    match record {
        None => Ok(Map::new()),
        Some(value) if !truthy(value) => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err(failed("lane record must be an object")),
    }
}

fn record_instant(record: &Map<String, Value>, key: &str) -> Option<Instant> {
    match record.get(key)? {
        Value::String(text) => parse_dt(text),
        // `str(value)` of an integer is its decimal spelling, which
        // `fromisoformat` can read as a basic date (`20260714`).
        Value::Number(number) if number.is_i64() => {
            let int = number.as_i64().filter(|n| *n != 0)?;
            parse_dt(&int.to_string())
        }
        _ => None,
    }
}

/// `circuit_status`.
pub fn circuit_status(record: &Map<String, Value>, now: Instant) -> Result<Value, OpsError> {
    let expires_at = record_instant(record, "circuit_expires_at");
    let circuit_open = record.get("circuit_open").is_some_and(truthy);
    let open_now = circuit_open && expires_at.is_some_and(|expires| expires > now);
    let field = |key: &str| record.get(key).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "lane": field("lane"),
        "consecutive_failures": int_or_zero(record.get("consecutive_failures"))?,
        "circuit_open": open_now,
        "circuit_reason": field("circuit_reason"),
        "circuit_expires_at": expires_at.map(Instant::isoformat_jst),
        "last_failure_code": field("last_failure_code"),
        "last_failure_at": field("last_failure_at"),
        "fallback_used": record.get("fallback_used").is_some_and(truthy),
        "fallback_lane": field("fallback_lane"),
        "last_success_at": field("last_success_at"),
    }))
}

fn set_status_field(status: &mut Value, key: &str, value: Value) {
    if let Some(map) = status.as_object_mut() {
        map.insert(key.to_owned(), value);
    }
}

fn string_or_null(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |text| Value::String(text.to_owned()))
}

/// Who and what a failure belongs to.
pub struct FailureLane<'a> {
    pub lane: &'a str,
    pub agent_name: Option<&'a str>,
    pub model_provider: Option<&'a str>,
    pub model_name: Option<&'a str>,
}

/// `record_lane_failure`; mutates `state` like the Python function.
pub fn record_lane_failure(
    state: &mut Value,
    who: &FailureLane<'_>,
    failure_code: &str,
    now: Instant,
) -> Result<Value, OpsError> {
    let record = lane_record(state, who.lane)?;
    record.insert("lane".into(), Value::String(who.lane.to_owned()));
    record.insert("agent_name".into(), string_or_null(who.agent_name));
    record.insert("model_provider".into(), string_or_null(who.model_provider));
    record.insert("model_name".into(), string_or_null(who.model_name));
    let stamp = Value::String(now.isoformat_jst());
    if !CIRCUIT_FAILURE_CODES.contains(&failure_code) {
        record.insert(
            "last_non_circuit_failure_code".into(),
            Value::String(failure_code.to_owned()),
        );
        record.insert("last_non_circuit_failure_at".into(), stamp);
        return circuit_status(record, now);
    }

    let previous_is_circuit = match record.get("last_failure_code") {
        // `str(record.get("last_failure_code") or "")`: only a string can equal
        // one of the circuit codes.
        Some(Value::String(code)) => CIRCUIT_FAILURE_CODES.contains(&code.as_str()),
        _ => false,
    };
    let failures = if previous_is_circuit {
        int_or_zero(record.get("consecutive_failures"))?
            .checked_add(1)
            .ok_or_else(|| failed("consecutive_failures overflow"))?
    } else {
        1
    };
    record.insert("consecutive_failures".into(), json!(failures));
    record.insert(
        "last_failure_code".into(),
        Value::String(failure_code.to_owned()),
    );
    record.insert("last_failure_at".into(), stamp);

    let mut opened = false;
    if failures >= CONSECUTIVE_FAILURE_THRESHOLD {
        let expires = now
            .plus_minutes(cooldown_minutes_for(failure_code))
            .ok_or_else(|| failed("circuit expiry is out of range"))?;
        record.insert("circuit_open".into(), Value::Bool(true));
        record.insert(
            "circuit_reason".into(),
            Value::String(format!("{failure_code}_consecutive_threshold")),
        );
        record.insert(
            "circuit_expires_at".into(),
            Value::String(expires.isoformat_jst()),
        );
        opened = true;
    }
    let mut status = circuit_status(record, now)?;
    set_status_field(&mut status, "opened_circuit", Value::Bool(opened));
    Ok(status)
}

/// `record_lane_success`; mutates `state`.
pub fn record_lane_success(state: &mut Value, lane: &str, now: Instant) -> Result<Value, OpsError> {
    let record = lane_record(state, lane)?;
    record.insert("lane".into(), Value::String(lane.to_owned()));
    record.insert("consecutive_failures".into(), json!(0));
    record.insert("circuit_open".into(), Value::Bool(false));
    record.insert("circuit_reason".into(), Value::Null);
    record.insert("circuit_expires_at".into(), Value::Null);
    record.insert("fallback_used".into(), Value::Bool(false));
    record.insert("fallback_lane".into(), Value::Null);
    record.insert("last_success_at".into(), Value::String(now.isoformat_jst()));
    circuit_status(record, now)
}

/// `evaluate_lane_admission`.
pub fn evaluate_lane_admission(state: &Value, lane: &str, now: Instant) -> Result<Value, OpsError> {
    let status = circuit_status(&stored_record(state, lane)?, now)?;
    if status["circuit_open"] == Value::Bool(true) {
        return Ok(json!({
            "admit": false,
            "reason": "provider_capacity_circuit_open",
            "lane": lane,
            "circuit_reason": status["circuit_reason"],
            "circuit_expires_at": status["circuit_expires_at"],
            "consecutive_failures": status["consecutive_failures"],
        }));
    }
    Ok(json!({
        "admit": true,
        "reason": null,
        "lane": lane,
        "consecutive_failures": status["consecutive_failures"],
    }))
}

/// Arguments of `evaluate_fallback_reroute`.
pub struct RerouteRequest<'a> {
    pub source_lane: &'a str,
    pub source_agent: Option<&'a str>,
    pub target_agent: Option<&'a str>,
    pub target_lane: Option<&'a str>,
}

/// `evaluate_fallback_reroute`: the checks run in this order and the first that
/// applies wins: `no_automatic_fallback`, `fallback_already_used`,
/// `fallback_target_lane_circuit_open`, `same_lane_reroute_forbidden`,
/// `circuit_not_open`, else allow.
pub fn evaluate_fallback_reroute(
    state: &Value,
    request: &RerouteRequest<'_>,
    now: Instant,
) -> Result<Value, OpsError> {
    let record = stored_record(state, request.source_lane)?;
    let status = circuit_status(&record, now)?;
    let (target_agent_name, reroute_reason) = fallback_for_agent(request.source_agent);
    let resolved_target_agent = request
        .target_agent
        .filter(|name| !name.is_empty())
        .or(target_agent_name);
    let Some(resolved_target_agent) = resolved_target_agent else {
        return Ok(json!({
            "allow": false,
            "reason": "no_automatic_fallback",
            "source_lane": request.source_lane,
            "target_lane": request.target_lane,
            "target_agent": null,
            "reroute_reason": reroute_reason,
            "fallback_used": false,
        }));
    };
    let resolved_target_lane = match request.target_lane {
        Some(lane) if !lane.is_empty() => lane.to_owned(),
        _ => lane_key(Some(resolved_target_agent), None, None),
    };
    let denied = |reason: &str, fallback_used: bool| {
        json!({
            "allow": false,
            "reason": reason,
            "source_lane": request.source_lane,
            "target_lane": resolved_target_lane,
            "target_agent": resolved_target_agent,
            "reroute_reason": reroute_reason,
            "fallback_used": fallback_used,
        })
    };

    if record.get("fallback_used").is_some_and(truthy) {
        return Ok(denied("fallback_already_used", true));
    }
    let target_admission = evaluate_lane_admission(state, &resolved_target_lane, now)?;
    if target_admission["admit"] == Value::Bool(false) {
        return Ok(denied("fallback_target_lane_circuit_open", false));
    }
    if request.source_lane == resolved_target_lane {
        return Ok(denied("same_lane_reroute_forbidden", false));
    }
    let circuit_open = status["circuit_open"] == Value::Bool(true);
    let failures = status["consecutive_failures"].as_i64().unwrap_or(0);
    if !circuit_open && failures < CONSECUTIVE_FAILURE_THRESHOLD {
        return Ok(denied("circuit_not_open", false));
    }
    Ok(json!({
        "allow": true,
        "reason": null,
        "source_lane": request.source_lane,
        "target_lane": resolved_target_lane,
        "target_agent": resolved_target_agent,
        "reroute_reason": reroute_reason,
        "fallback_used": false,
    }))
}

/// `mark_fallback_used`; mutates `state`.
pub fn mark_fallback_used(
    state: &mut Value,
    source_lane: &str,
    target_lane: &str,
    now: Instant,
    reroute_reason: &str,
) -> Result<Value, OpsError> {
    let record = lane_record(state, source_lane)?;
    record.insert("fallback_used".into(), Value::Bool(true));
    record.insert(
        "fallback_lane".into(),
        Value::String(target_lane.to_owned()),
    );
    record.insert("fallback_at".into(), Value::String(now.isoformat_jst()));
    record.insert(
        "fallback_reason".into(),
        Value::String(reroute_reason.to_owned()),
    );
    circuit_status(record, now)
}

/// `apply_failure_observation` with a plain observation object.
pub fn apply_failure_observation(
    state: &mut Value,
    observation: &Map<String, Value>,
    agent_name: Option<&str>,
    now: Instant,
) -> Result<Value, OpsError> {
    let failure_code = required_string(observation, "failure_code")?;
    let model_provider = optional_string(observation, "model_provider")?;
    let model_name = optional_string(observation, "model_name")?;
    let lane = lane_key(agent_name, model_provider, model_name);
    record_lane_failure(
        state,
        &FailureLane {
            lane: &lane,
            agent_name,
            model_provider,
            model_name,
        },
        failure_code,
        now,
    )
}

/// `apply_success_observation`; mutates `state`.
pub fn apply_success_observation(
    state: &mut Value,
    agent_name: Option<&str>,
    model_provider: Option<&str>,
    model_name: Option<&str>,
    now: Instant,
) -> Result<Value, OpsError> {
    let lane = lane_key(agent_name, model_provider, model_name);
    record_lane_success(state, &lane, now)
}

/// `suggest_route_with_circuit_breaker`: read-only.
pub fn suggest_route_with_circuit_breaker(
    state: &Value,
    suggested_agent: &str,
    model_provider: Option<&str>,
    model_name: Option<&str>,
    now: Instant,
) -> Result<Value, OpsError> {
    let source_lane = lane_key(Some(suggested_agent), model_provider, model_name);
    let admission = evaluate_lane_admission(state, &source_lane, now)?;
    if admission["admit"] != Value::Bool(false) {
        return Ok(json!({
            "suggested_agent": suggested_agent,
            "source_lane": source_lane,
            "route_reason": "lane_admission_ok",
            "circuit_breaker": admission,
            "rerouted": false,
        }));
    }
    let fallback = evaluate_fallback_reroute(
        state,
        &RerouteRequest {
            source_lane: &source_lane,
            source_agent: Some(suggested_agent),
            target_agent: None,
            target_lane: None,
        },
        now,
    )?;
    if fallback["allow"] != Value::Bool(true) {
        let reason = match &fallback["reason"] {
            reason if truthy(reason) => reason.clone(),
            _ => json!("provider_capacity_circuit_open"),
        };
        return Ok(json!({
            "suggested_agent": suggested_agent,
            "source_lane": source_lane,
            "route_reason": reason,
            "circuit_breaker": admission,
            "fallback": fallback,
            "rerouted": false,
            "blocked": true,
        }));
    }
    Ok(json!({
        "suggested_agent": fallback["target_agent"],
        "source_lane": source_lane,
        "target_lane": fallback["target_lane"],
        "route_reason": fallback["reroute_reason"],
        "circuit_breaker": admission,
        "fallback": fallback,
        "rerouted": true,
    }))
}

/// `observe_route_with_circuit_breaker`: works on a deep copy of `state`, which
/// the caller's value never sees. `state_after_fallback` appears only when the
/// route was rerouted.
pub fn observe_route_with_circuit_breaker(
    state: &Value,
    suggested_agent: &str,
    model_provider: Option<&str>,
    model_name: Option<&str>,
    now: Instant,
) -> Result<Value, OpsError> {
    let mut suggestion = suggest_route_with_circuit_breaker(
        state,
        suggested_agent,
        model_provider,
        model_name,
        now,
    )?;
    if suggestion["rerouted"] != Value::Bool(true) {
        return Ok(suggestion);
    }
    let mut working = state.clone();
    let text = |key: &str| match &suggestion[key] {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    mark_fallback_used(
        &mut working,
        &text("source_lane"),
        &text("target_lane"),
        now,
        &text("route_reason"),
    )?;
    set_status_field(&mut suggestion, "state_after_fallback", working);
    Ok(suggestion)
}

// ---------------------------------------------------------------------------
// stdio handler
// ---------------------------------------------------------------------------

/// Wrapper for a function that mutates `state` in Python.
fn mutated(state: Value, result: Value) -> Value {
    json!({ "state": state, "result": result })
}

/// Handle one stdio request; `op` names the Python function.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = object_of(&request)?;
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("op must be a string"))?;
    match op {
        "state_path" => Ok(Value::String(state_path(required_string(
            request,
            "vault_root",
        )?))),
        "empty_state" => Ok(empty_state()),
        "lane_key" => Ok(Value::String(lane_key(
            optional_string(request, "agent_name")?,
            optional_string(request, "model_provider")?,
            optional_string(request, "model_name")?,
        ))),
        "cooldown_minutes_for" => Ok(json!(cooldown_minutes_for(required_string(
            request,
            "failure_code"
        )?))),
        "fallback_for_agent" => {
            optional_string(request, "failure_code")?;
            let (agent, reason) = fallback_for_agent(optional_string(request, "agent_name")?);
            Ok(json!([agent, reason]))
        }
        "circuit_status" => {
            let now = request_now(request)?;
            let record = match request.get("record") {
                None => Map::new(),
                Some(value) if !truthy(value) => Map::new(),
                Some(Value::Object(map)) => map.clone(),
                Some(_) => return Err(invalid("record must be an object or null")),
            };
            circuit_status(&record, now)
        }
        "record_lane_failure" => {
            let now = request_now(request)?;
            let mut state = request_state(request)?;
            let status = record_lane_failure(
                &mut state,
                &FailureLane {
                    lane: required_string(request, "lane")?,
                    agent_name: optional_string(request, "agent_name")?,
                    model_provider: optional_string(request, "model_provider")?,
                    model_name: optional_string(request, "model_name")?,
                },
                required_string(request, "failure_code")?,
                now,
            )?;
            Ok(mutated(state, status))
        }
        "record_lane_success" => {
            let now = request_now(request)?;
            let mut state = request_state(request)?;
            let status = record_lane_success(&mut state, required_string(request, "lane")?, now)?;
            Ok(mutated(state, status))
        }
        "evaluate_lane_admission" => evaluate_lane_admission(
            &request_state(request)?,
            required_string(request, "lane")?,
            request_now(request)?,
        ),
        "evaluate_fallback_reroute" => {
            optional_string(request, "failure_code")?;
            evaluate_fallback_reroute(
                &request_state(request)?,
                &RerouteRequest {
                    source_lane: required_string(request, "source_lane")?,
                    source_agent: optional_string(request, "source_agent")?,
                    target_agent: optional_string(request, "target_agent")?,
                    target_lane: optional_string(request, "target_lane")?,
                },
                request_now(request)?,
            )
        }
        "mark_fallback_used" => {
            let now = request_now(request)?;
            let mut state = request_state(request)?;
            let status = mark_fallback_used(
                &mut state,
                required_string(request, "source_lane")?,
                required_string(request, "target_lane")?,
                now,
                required_string(request, "reroute_reason")?,
            )?;
            Ok(mutated(state, status))
        }
        "apply_failure_observation" => {
            let now = request_now(request)?;
            let mut state = request_state(request)?;
            let observation = request
                .get("observation")
                .and_then(Value::as_object)
                .ok_or_else(|| invalid("observation must be an object"))?;
            let status = apply_failure_observation(
                &mut state,
                observation,
                optional_string(request, "agent_name")?,
                now,
            )?;
            Ok(mutated(state, status))
        }
        "apply_success_observation" => {
            let now = request_now(request)?;
            let mut state = request_state(request)?;
            let status = apply_success_observation(
                &mut state,
                optional_string(request, "agent_name")?,
                optional_string(request, "model_provider")?,
                optional_string(request, "model_name")?,
                now,
            )?;
            Ok(mutated(state, status))
        }
        "suggest_route_with_circuit_breaker" => {
            optional_string(request, "failure_code")?;
            suggest_route_with_circuit_breaker(
                &request_state(request)?,
                required_string(request, "suggested_agent")?,
                optional_string(request, "model_provider")?,
                optional_string(request, "model_name")?,
                request_now(request)?,
            )
        }
        "observe_route_with_circuit_breaker" => {
            optional_string(request, "failure_code")?;
            observe_route_with_circuit_breaker(
                &request_state(request)?,
                required_string(request, "suggested_agent")?,
                optional_string(request, "model_provider")?,
                optional_string(request, "model_name")?,
                request_now(request)?,
            )
        }
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}
