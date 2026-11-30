//! Review drain mode hysteresis gate over an already-loaded policy and state.
//!
//! Python stays the authority (`review_drain_common.py` in the vault). This
//! crate ports only the deterministic core: `evaluate`, `_parse`, and the
//! `DEFAULTS` resolution performed by `load_policy`. It reads no policy file,
//! writes no state file and never decides whether a controller may execute
//! work; the caller owns persistence and every execution gate. An `active`
//! result is a hysteresis decision, not an authorization.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, UtcOffset};

/// Hours without a new backlog low before the gate reports `stalled`.
pub const DEFAULT_STALL_ALERT_HOURS: i64 = 24;

// The keys `DEFAULTS` declares; `load_policy` copies only these from a file.
const POLICY_KEYS: [&str; 5] = [
    "enabled",
    "enter_at",
    "exit_at",
    "stall_alert_hours",
    "sentinel_boost",
];

/// The Python `DEFAULTS` policy: dormant until a policy file enables it.
#[must_use]
pub fn default_policy() -> Map<String, Value> {
    let mut policy = Map::new();
    policy.insert("enabled".into(), Value::Bool(false));
    policy.insert("enter_at".into(), Value::Null);
    policy.insert("exit_at".into(), Value::Null);
    policy.insert("stall_alert_hours".into(), json!(DEFAULT_STALL_ALERT_HOURS));
    policy.insert("sentinel_boost".into(), Value::Bool(true));
    policy
}

// Python truthiness, used by `bool(policy.get(...))` reads.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

// Python `isinstance(value, int)`: booleans are integers too.
fn integer(value: Option<&Value>) -> Option<i128> {
    match value {
        Some(Value::Bool(flag)) => Some(i128::from(*flag)),
        Some(Value::Number(number)) if number.is_i64() => number.as_i64().map(i128::from),
        Some(Value::Number(number)) if number.is_u64() => number.as_u64().map(i128::from),
        _ => None,
    }
}

// Any Python number, booleans included; used for the band comparisons.
fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn at_least(left: i128, right: &Value) -> Option<bool> {
    match integer(Some(right)) {
        Some(right) => Some(left >= right),
        None => numeric(right).map(|right| left as f64 >= right),
    }
}

fn above(left: i128, right: &Value) -> Option<bool> {
    match integer(Some(right)) {
        Some(right) => Some(left > right),
        None => numeric(right).map(|right| left as f64 > right),
    }
}

/// Apply `DEFAULTS` to an already-supplied policy and validate the band.
///
/// Mirrors `load_policy` without the file read: unknown keys are dropped, a
/// band that is not `int` with `0 <= exit_at < enter_at` disables the gate
/// instead of stopping execution.
#[must_use]
pub fn resolve_policy(policy: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut resolved = default_policy();
    if let Some(policy) = policy {
        for key in POLICY_KEYS {
            if let Some(value) = policy.get(key) {
                resolved.insert(key.to_owned(), value.clone());
            }
        }
    }
    let enter = integer(resolved.get("enter_at"));
    let exit = integer(resolved.get("exit_at"));
    let band_is_valid = match (enter, exit) {
        (Some(enter), Some(exit)) => 0 <= exit && exit < enter,
        _ => false,
    };
    if !band_is_valid {
        resolved.insert("enabled".into(), Value::Bool(false));
    }
    resolved
}

/// Python `datetime.isoformat()` for an offset-bearing timestamp.
#[must_use]
pub fn isoformat(stamp: OffsetDateTime) -> String {
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        stamp.year(),
        u8::from(stamp.month()),
        stamp.day(),
        stamp.hour(),
        stamp.minute(),
        stamp.second(),
    );
    if stamp.microsecond() != 0 {
        text.push_str(&format!(".{:06}", stamp.microsecond()));
    }
    let offset = stamp.offset().whole_seconds();
    let absolute = offset.unsigned_abs();
    text.push_str(&format!(
        "{}{:02}:{:02}",
        if offset < 0 { '-' } else { '+' },
        absolute / 3_600,
        (absolute % 3_600) / 60
    ));
    text
}

/// Parse an offset-bearing RFC 3339 timestamp at Python's microsecond precision.
///
/// The controller writes RFC 3339 with an offset. A naive, date-only or
/// otherwise unparsable value yields `None`, matching `_parse`'s rejection of
/// any datetime without a time zone.
#[must_use]
pub fn parse_timestamp(raw: &str) -> Option<OffsetDateTime> {
    let parsed = OffsetDateTime::parse(raw, &Rfc3339).ok()?;
    parsed.replace_nanosecond(parsed.microsecond() * 1000).ok()
}

/// Python `_parse`: a timestamp for an already-stored state value, else `None`.
#[must_use]
pub fn parse_value(value: Option<&Value>) -> Option<OffsetDateTime> {
    parse_timestamp(value?.as_str()?)
}

/// Python `state.get("active") is True`.
#[must_use]
pub fn state_is_active(state: &Map<String, Value>) -> bool {
    state.get("active") == Some(&Value::Bool(true))
}

// Python `timedelta(hours=...)` rounded to its microsecond resolution.
fn stall_window_hours(policy: &Map<String, Value>) -> Result<f64, OpsError> {
    let raw = policy.get("stall_alert_hours").unwrap_or(&Value::Null);
    let hours = match raw {
        Value::Null => DEFAULT_STALL_ALERT_HOURS as f64,
        Value::Bool(flag) => {
            if *flag {
                1.0
            } else {
                DEFAULT_STALL_ALERT_HOURS as f64
            }
        }
        Value::Number(number) => match number.as_f64() {
            Some(hours) if hours != 0.0 => hours,
            _ => DEFAULT_STALL_ALERT_HOURS as f64,
        },
        Value::String(text) if text.is_empty() => DEFAULT_STALL_ALERT_HOURS as f64,
        Value::String(text) => text
            .parse::<f64>()
            .map_err(|_| OpsError::invalid_request("stall_alert_hours must be numeric"))?,
        _ => {
            return Err(OpsError::invalid_request(
                "stall_alert_hours must be numeric",
            ))
        }
    };
    Ok(hours)
}

// `timedelta(hours=h)` keeps microsecond resolution and rounds half to even.
fn stall_window(hours: f64) -> Result<Duration, OpsError> {
    let microseconds = (hours * 3_600_000_000.0).round_ties_even();
    if !microseconds.is_finite() || microseconds.abs() > 9.2e18 {
        return Err(OpsError::invalid_request(
            "stall_alert_hours is out of range",
        ));
    }
    Ok(Duration::microseconds(microseconds as i64))
}

/// Return the gate for this pass. An unknown count keeps the previous decision.
///
/// # Errors
///
/// Returns `invalid_request` when the policy band is not numeric or the
/// stall window cannot be represented; Python would raise instead.
pub fn evaluate(
    count: &Value,
    policy: &Map<String, Value>,
    state: &Map<String, Value>,
    now: OffsetDateTime,
) -> Result<Value, OpsError> {
    let now = now.to_offset(UtcOffset::UTC);
    let mut gate = Map::new();
    gate.insert(
        "enabled".into(),
        Value::Bool(truthy(policy.get("enabled").unwrap_or(&Value::Null))),
    );
    gate.insert(
        "enter_at".into(),
        policy.get("enter_at").cloned().unwrap_or(Value::Null),
    );
    gate.insert(
        "exit_at".into(),
        policy.get("exit_at").cloned().unwrap_or(Value::Null),
    );
    gate.insert("count".into(), count.clone());
    if !truthy(policy.get("enabled").unwrap_or(&Value::Null)) {
        gate.insert("active".into(), Value::Bool(false));
        gate.insert("reason".into(), json!("disabled"));
        return Ok(Value::Object(gate));
    }

    let was_active = state_is_active(state);
    let Some(count_int) = integer(Some(count)) else {
        for key in ["entered_at", "low", "low_at"] {
            gate.insert(
                key.to_owned(),
                state.get(key).cloned().unwrap_or(Value::Null),
            );
        }
        gate.insert("active".into(), Value::Bool(was_active));
        gate.insert("reason".into(), json!("count_unknown_keep_previous"));
        return Ok(Value::Object(gate));
    };

    let enter = policy.get("enter_at").cloned().unwrap_or(Value::Null);
    let exit = policy.get("exit_at").cloned().unwrap_or(Value::Null);
    let entering = at_least(count_int, &enter)
        .ok_or_else(|| OpsError::invalid_request("policy enter_at must be numeric"))?;
    let draining = above(count_int, &exit)
        .ok_or_else(|| OpsError::invalid_request("policy exit_at must be numeric"))?;
    let (active, reason) = if entering {
        (true, "at_or_above_enter")
    } else if was_active && draining {
        (true, "draining_to_exit")
    } else {
        (
            false,
            if was_active {
                "below_exit"
            } else {
                "below_enter"
            },
        )
    };
    if !active {
        gate.insert("active".into(), Value::Bool(false));
        gate.insert("reason".into(), json!(reason));
        return Ok(Value::Object(gate));
    }

    let entered = was_active
        .then(|| parse_value(state.get("entered_at")))
        .flatten()
        .unwrap_or(now);
    let mut low = was_active
        .then(|| state.get("low").cloned())
        .flatten()
        .filter(|low| integer(Some(low)).is_some());
    let low_at = low.as_ref().and_then(|_| parse_value(state.get("low_at")));
    let reset = match (&low, low_at, integer(low.as_ref())) {
        (Some(_), Some(_), Some(low)) => count_int < low,
        _ => true,
    };
    if reset {
        low = Some(count.clone());
    }
    let low_at = if reset { now } else { low_at.unwrap_or(now) };
    let stalled = now - low_at >= stall_window(stall_window_hours(policy)?)?;

    gate.insert("active".into(), Value::Bool(true));
    gate.insert("reason".into(), json!(reason));
    gate.insert("entered_at".into(), json!(isoformat(entered)));
    gate.insert("low".into(), low.unwrap_or_else(|| count.clone()));
    gate.insert("low_at".into(), json!(isoformat(low_at)));
    gate.insert("stalled".into(), Value::Bool(stalled));
    gate.insert(
        "sentinel_boost".into(),
        Value::Bool(truthy(policy.get("sentinel_boost").unwrap_or(&Value::Null))),
    );
    Ok(Value::Object(gate))
}

fn object<'a>(
    request: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, OpsError> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(fields)) => Ok(Some(fields)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be an object"
        ))),
    }
}

/// Wire handler. Every field the Python function reads is supplied by the caller.
///
/// # Errors
///
/// Returns `invalid_request` for an unknown operation, a non-object policy or
/// state, or a missing/invalid `now`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("operation must be a string"))?;
    match operation {
        "evaluate" => {
            // The caller supplies the policy `load_policy` already resolved.
            // Omitting it means no policy was loaded, so DEFAULTS apply.
            let policy = object(request, "policy")?.cloned().unwrap_or_default();
            let state = object(request, "state")?.cloned().unwrap_or_default();
            let now = request
                .get("now")
                .and_then(Value::as_str)
                .and_then(parse_timestamp)
                .ok_or_else(|| {
                    OpsError::invalid_request("now must be an offset-bearing RFC 3339 timestamp")
                })?;
            evaluate(
                request.get("count").unwrap_or(&Value::Null),
                &policy,
                &state,
                now,
            )
        }
        "parse" => {
            Ok(parse_value(request.get("value"))
                .map_or(Value::Null, |stamp| json!(isoformat(stamp))))
        }
        "resolve_policy" => Ok(Value::Object(resolve_policy(object(request, "policy")?))),
        _ => Err(OpsError::invalid_request("unsupported operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn policy() -> Map<String, Value> {
        let mut policy = Map::new();
        policy.insert("enabled".into(), Value::Bool(true));
        policy.insert("enter_at".into(), json!(40));
        policy.insert("exit_at".into(), json!(30));
        policy.insert("stall_alert_hours".into(), json!(24));
        policy.insert("sentinel_boost".into(), Value::Bool(true));
        policy
    }

    fn t0() -> OffsetDateTime {
        datetime!(2026-11-07 01:00:00 UTC)
    }

    fn gate(count: Value, state: Value) -> Value {
        evaluate(&count, &policy(), state.as_object().unwrap(), t0()).unwrap()
    }

    #[test]
    fn disabled_never_opens_the_gate() {
        let mut dormant = Map::new();
        dormant.insert("enabled".into(), Value::Bool(false));
        let gate = evaluate(&json!(99), &dormant, &Map::new(), t0()).unwrap();
        assert_eq!(
            gate,
            json!({"enabled": false, "enter_at": null, "exit_at": null, "count": 99,
                   "active": false, "reason": "disabled"})
        );
    }

    #[test]
    fn unknown_count_keeps_the_previous_decision_and_state() {
        let active = gate(json!(60), json!({}));
        let kept = evaluate(&Value::Null, &policy(), active.as_object().unwrap(), t0()).unwrap();
        assert_eq!(kept["active"], json!(true));
        assert_eq!(kept["reason"], json!("count_unknown_keep_previous"));
        assert_eq!(kept["low"], json!(60));
        assert_eq!(kept["entered_at"], json!("2026-11-07T01:00:00+00:00"));
        let dormant = evaluate(&Value::Null, &policy(), &Map::new(), t0()).unwrap();
        assert_eq!(dormant["active"], json!(false));
        assert_eq!(dormant["entered_at"], Value::Null);
        // A float count is not a Python int, so it also keeps the decision.
        assert_eq!(
            gate(json!(60.0), json!({}))["reason"],
            json!("count_unknown_keep_previous")
        );
    }

    #[test]
    fn enter_boundary_opens_and_records_entry() {
        assert_eq!(gate(json!(39), json!({}))["active"], json!(false));
        assert_eq!(gate(json!(39), json!({}))["reason"], json!("below_enter"));
        let gate = gate(json!(40), json!({}));
        assert_eq!(gate["active"], json!(true));
        assert_eq!(gate["reason"], json!("at_or_above_enter"));
        assert_eq!(gate["entered_at"], json!("2026-11-07T01:00:00+00:00"));
        assert_eq!(gate["low"], json!(40));
        assert_eq!(gate["stalled"], json!(false));
        assert_eq!(gate["sentinel_boost"], json!(true));
    }

    #[test]
    fn inside_band_keeps_draining_until_exit_equality() {
        let entered = gate(json!(60), json!({}));
        let inside = evaluate(
            &json!(35),
            &policy(),
            entered.as_object().unwrap(),
            t0() + Duration::hours(1),
        )
        .unwrap();
        assert_eq!(inside["active"], json!(true));
        assert_eq!(inside["reason"], json!("draining_to_exit"));
        assert_eq!(inside["entered_at"], json!("2026-11-07T01:00:00+00:00"));
        assert_eq!(inside["low"], json!(35));
        assert_eq!(inside["low_at"], json!("2026-11-07T02:00:00+00:00"));
        let exit = evaluate(
            &json!(30),
            &policy(),
            inside.as_object().unwrap(),
            t0() + Duration::hours(2),
        )
        .unwrap();
        assert_eq!(exit["active"], json!(false));
        assert_eq!(exit["reason"], json!("below_exit"));
        assert!(exit.get("low").is_none());
    }

    #[test]
    fn a_new_low_resets_the_stall_clock() {
        let entered = gate(json!(60), json!({}));
        let flat = evaluate(
            &json!(61),
            &policy(),
            entered.as_object().unwrap(),
            t0() + Duration::hours(23),
        )
        .unwrap();
        assert_eq!(flat["stalled"], json!(false));
        let stalled = evaluate(
            &json!(61),
            &policy(),
            flat.as_object().unwrap(),
            t0() + Duration::hours(24),
        )
        .unwrap();
        assert_eq!(stalled["stalled"], json!(true));
        assert_eq!(stalled["low"], json!(60));
        let lower = evaluate(
            &json!(59),
            &policy(),
            stalled.as_object().unwrap(),
            t0() + Duration::hours(25),
        )
        .unwrap();
        assert_eq!(lower["stalled"], json!(false));
        assert_eq!(lower["low"], json!(59));
        assert_eq!(lower["low_at"], json!("2026-11-08T02:00:00+00:00"));
    }

    #[test]
    fn a_malformed_state_timestamp_restarts_the_window() {
        let gate = evaluate(
            &json!(60),
            &policy(),
            json!({"active": true, "low": 42, "low_at": "yesterday"})
                .as_object()
                .unwrap(),
            t0(),
        )
        .unwrap();
        assert_eq!(gate["low"], json!(60));
        assert_eq!(gate["entered_at"], json!("2026-11-07T01:00:00+00:00"));
    }

    #[test]
    fn policy_defaults_are_dormant_and_validate_the_band() {
        assert_eq!(
            Value::Object(resolve_policy(None)),
            json!({"enabled": false, "enter_at": null, "exit_at": null,
                   "stall_alert_hours": 24, "sentinel_boost": true})
        );
        let supplied = json!({"enabled": true, "enter_at": 40, "exit_at": 30, "extra": "dropped"});
        let resolved = resolve_policy(supplied.as_object());
        assert_eq!(resolved["enabled"], json!(true));
        assert_eq!(resolved["sentinel_boost"], json!(true));
        assert!(resolved.get("extra").is_none());
        let equal = json!({"enabled": true, "enter_at": 30, "exit_at": 30});
        assert_eq!(resolve_policy(equal.as_object())["enabled"], json!(false));
    }

    #[test]
    fn parse_requires_an_offset_and_truncates_to_microseconds() {
        let stamp = parse_timestamp("2026-08-01T00:00:00.123456789Z").unwrap();
        assert_eq!(isoformat(stamp), "2026-08-01T00:00:00.123456+00:00");
        assert_eq!(
            isoformat(parse_timestamp("2026-08-01T00:00:00+09:00").unwrap()),
            "2026-08-01T00:00:00+09:00"
        );
        // A seconds-resolution offset is outside the controller's wire format.
        assert!(parse_timestamp("2026-08-01T00:00:00+05:30:30").is_none());
        assert!(parse_timestamp("2026-08-01T00:00:00").is_none());
        assert!(parse_timestamp("2026-08-01").is_none());
        assert!(parse_timestamp("not a time").is_none());
        // Python accepts this compact form; the wire format does not.
        assert!(parse_timestamp("20261107T010000Z").is_none());
        assert!(parse_value(Some(&json!(20260801))).is_none());
    }

    #[test]
    fn handle_rejects_invalid_requests() {
        assert!(handle(json!({"operation": "unknown"})).is_err());
        assert!(handle(json!({"operation": "evaluate", "now": "2026-11-07T01:00:00"})).is_err());
        assert!(handle(
            json!({"operation": "evaluate", "now": "2026-11-07T01:00:00Z",
                              "policy": []})
        )
        .is_err());
    }
}
