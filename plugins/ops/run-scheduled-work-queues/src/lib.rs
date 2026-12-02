//! Offline coalescing decision for the scheduled work-queue tick.
//!
//! This crate ports `recent_tick` and the coalesced branch of
//! `coalesced_or_run` from the vault's `run-scheduled-work-queues.py`. It reads
//! the caller-supplied previous tick state text and an explicit "now" timestamp
//! and answers whether this tick must be coalesced. A tick is never run,
//! scheduled or recorded here: the state write and the dispatch belong to the
//! controller.

mod stamp;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

/// A tick that starts within this gap of a finished one sees the same board, so
/// it is coalesced. Ported from `run-scheduled-work-queues.MIN_TICK_GAP`.
pub const MIN_TICK_GAP_SECONDS: i64 = 4 * 60;

const MIN_TICK_GAP_MICROS: i64 = MIN_TICK_GAP_SECONDS * 1_000_000;

/// The `reason` the Python controller reports for a coalesced tick.
pub const COALESCE_REASON: &str = "previous_tick_finished_recently";

/// Python's `recent_tick`: return `finished_at` when the previous tick finished
/// no earlier than `now` and less than `MIN_TICK_GAP` before it.
///
/// `previous_state` is the state file's text or `null` when it is absent
/// (Python's unreadable-file path). Unreadable or unexpected JSON, a missing or
/// non-text `finished_at`, a naive timestamp and a future timestamp all mean
/// "no recent tick".
fn recent_tick(previous_state: Option<&str>, now: i64) -> Option<String> {
    let state: Value = serde_json::from_str(previous_state?).ok()?;
    // Python indexes the decoded value; anything without a text `finished_at`
    // raises TypeError or KeyError, which `recent_tick` turns into None.
    let finished = state.get("finished_at")?.as_str()?;
    let finished = stamp::parse(finished)?;
    // Python returns None for a naive datetime before comparing.
    if !finished.is_aware() {
        return None;
    }
    let gap = now - finished.instant();
    (0..MIN_TICK_GAP_MICROS).contains(&gap).then_some(())?;
    state["finished_at"].as_str().map(str::to_owned)
}

/// The coalesced result Python returns for a recent previous tick.
fn coalesced(previous_finished_at: &str) -> Value {
    json!({
        "ok": true,
        "health": "coalesced",
        "reason": COALESCE_REASON,
        "previous_finished_at": previous_finished_at,
        "todo_started": 0,
    })
}

fn now(text: &str) -> Result<i64, OpsError> {
    let parsed = stamp::parse(text)
        .ok_or_else(|| OpsError::invalid_request("scheduled_tick_now_unknown"))?;
    if !parsed.is_aware() {
        // Python compares with a naive datetime by raising TypeError; the
        // caller supplies `datetime.now(timezone.utc)`.
        return Err(OpsError::invalid_request(
            "scheduled_tick_now_must_be_aware",
        ));
    }
    Ok(parsed.instant())
}

/// Decide whether this tick is coalesced.
///
/// `previous_state` is the state file text the wrapper read (or `None` when the
/// file is absent), `now_text` the explicit timestamp. The coalesced result
/// reports health `coalesced`; `null` means no coalescing and the tick must run.
pub fn coalesce(previous_state: Option<&str>, now_text: &str) -> Result<Value, OpsError> {
    let now = now(now_text)?;
    Ok(recent_tick(previous_state, now).map_or(Value::Null, |finished| coalesced(&finished)))
}

/// Handle one request: `previous_state` (text or null) and `now` (ISO text).
///
/// The response is the Python function's value itself: the coalesced result
/// object, or `null` when the tick is not coalesced. See `testdata/README.md`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let previous_state = match request.get("previous_state") {
        Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.as_str()),
        Some(_) | None => {
            return Err(OpsError::invalid_request(
                "previous_state must be a string or null",
            ))
        }
    };
    let now_text = request
        .get("now")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("now must be a string"))?;
    coalesce(previous_state, now_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_is_four_minutes() {
        assert_eq!(MIN_TICK_GAP_SECONDS, 240);
    }

    #[test]
    fn exactly_four_minutes_runs_but_a_microsecond_less_coalesces() {
        let at_limit = r#"{"finished_at": "2026-11-05T06:56:00+00:00"}"#;
        let just_inside = r#"{"finished_at": "2026-11-05T06:56:00.000001+00:00"}"#;
        let now = "2026-11-05T07:00:00+00:00";
        assert_eq!(coalesce(Some(at_limit), now).unwrap(), Value::Null);
        assert_eq!(
            coalesce(Some(just_inside), now).unwrap()["health"],
            "coalesced"
        );
    }

    #[test]
    fn utc_offsets_compare_as_instants() {
        let state = r#"{"finished_at": "2026-11-05T15:59:00+09:00"}"#;
        assert_eq!(
            coalesce(Some(state), "2026-11-05T07:00:00+00:00").unwrap()["health"],
            "coalesced"
        );
    }

    #[test]
    fn naive_and_future_timestamps_never_coalesce() {
        let naive = r#"{"finished_at": "2026-11-05T06:59:00"}"#;
        let future = r#"{"finished_at": "2026-11-05T07:01:00+00:00"}"#;
        let now = "2026-11-05T07:00:00+00:00";
        assert_eq!(coalesce(Some(naive), now).unwrap(), Value::Null);
        assert_eq!(coalesce(Some(future), now).unwrap(), Value::Null);
    }

    #[test]
    fn previous_finished_at_is_verbatim() {
        let state = r#"{"finished_at": "2026-11-05 06:59:00+00:00"}"#;
        let result = coalesce(Some(state), "2026-11-05T07:00:00+00:00").unwrap();
        assert_eq!(result["previous_finished_at"], "2026-11-05 06:59:00+00:00");
    }
}
