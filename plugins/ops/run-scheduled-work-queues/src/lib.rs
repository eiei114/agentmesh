//! Deterministic port of the scheduled work-queue tick coalescing decision.
//!
//! This is the `recent_tick` window check and the coalesced result branch of
//! `coalesced_or_run` from the vault's `run-scheduled-work-queues.py`. The
//! caller supplies the previous tick-state file text (`state_text`, or `null`
//! when the file could not be read) and an explicit `now`. The port returns the
//! coalesced result Python returns, or `null` when the caller must run the tick.
//!
//! It never runs, schedules or dispatches a tick, and never reads or writes
//! state: the whole window decision is a pure function of those two inputs.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// Window between a finished tick and a queued tick that coalesces them.
///
/// The Python controller pins `MIN_TICK_GAP = timedelta(minutes=4)`; a tick that
/// starts this soon after a finished one sees the same board.
pub const MIN_TICK_GAP: Duration = Duration::minutes(4);

/// Nanoseconds per microsecond, Python's timestamp resolution.
const NANOS_PER_MICRO: u32 = 1_000;

/// Decide whether the previous tick finished inside the coalescing window.
///
/// The request is an object with `now` (an ISO-8601 timestamp carrying a UTC
/// offset) and `state_text` (the previous state file's text, `null` or absent
/// when it could not be read). The result is the Python coalesced dictionary,
/// or `null` when this tick must run: no recent tick, a future `finished_at`, a
/// naive or invalid timestamp, or unreadable state.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let now_text = request
        .get("now")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("now must be an ISO-8601 string"))?;
    let now = parse_timestamp(now_text).ok_or_else(|| {
        OpsError::invalid_request("now must be an ISO-8601 timestamp with a UTC offset")
    })?;
    let state_text = match request.get("state_text") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.as_str()),
        Some(_) => {
            return Err(OpsError::invalid_request(
                "state_text must be a string or null",
            ))
        }
    };
    Ok(coalesced_result(now, state_text).unwrap_or(Value::Null))
}

/// The coalesced branch of `coalesced_or_run`, or `None` when the tick must run.
fn coalesced_result(now: OffsetDateTime, state_text: Option<&str>) -> Option<Value> {
    let previous: Value = serde_json::from_str(state_text?).ok()?;
    let finished_text = previous.get("finished_at")?.as_str()?;
    let finished = parse_timestamp(finished_text)?;
    let gap = now - finished;
    if gap < Duration::ZERO || gap >= MIN_TICK_GAP {
        return None;
    }
    Some(json!({
        "ok": true,
        "health": "coalesced",
        "reason": "previous_tick_finished_recently",
        "previous_finished_at": finished_text,
        "todo_started": 0,
    }))
}

/// Parse the timestamp shapes `datetime.fromisoformat` accepts here.
///
/// Returns `None` for a naive timestamp, an unparseable one, or non-ASCII text,
/// which is exactly where the Python controller returns `None`.
fn parse_timestamp(text: &str) -> Option<OffsetDateTime> {
    if !text.is_ascii() {
        return None;
    }
    if let Some(local) = text.strip_suffix('Z') {
        return Some(parse_local(local)?.assume_offset(UtcOffset::UTC));
    }
    let (local, offset) = split_offset(text)?;
    Some(parse_local(local)?.assume_offset(parse_offset(offset)?))
}

/// Split a timestamp into its local part and its explicit UTC offset.
fn split_offset(text: &str) -> Option<(&str, &str)> {
    let start = text
        .char_indices()
        .filter(|(index, ch)| *index >= 10 && (*ch == '+' || *ch == '-'))
        .map(|(index, _)| index)
        .next_back()?;
    Some((&text[..start], &text[start..]))
}

/// Parse `+HH`, `+HH:MM`, `+HHMM` or `+HH:MM:SS`.
fn parse_offset(text: &str) -> Option<UtcOffset> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1_i8,
        b'-' => -1_i8,
        _ => return None,
    };
    let digits: String = text[1..].chars().filter(|ch| *ch != ':').collect();
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes, seconds) = match digits.len() {
        2 => (digits.parse::<i8>().ok()?, 0, 0),
        4 => (digits[..2].parse().ok()?, digits[2..].parse().ok()?, 0),
        6 => (
            digits[..2].parse().ok()?,
            digits[2..4].parse().ok()?,
            digits[4..].parse().ok()?,
        ),
        _ => return None,
    };
    UtcOffset::from_hms(sign * hours, sign * minutes, sign * seconds).ok()
}

/// Parse `YYYY-MM-DD`, then ` HH:MM[:SS[.ffffff]]` with `T` or a space separator.
fn parse_local(text: &str) -> Option<PrimitiveDateTime> {
    let bytes = text.as_bytes();
    if bytes.len() < 16 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b' ' && bytes[10] != b'T') {
        return None;
    }
    if bytes[13] != b':' {
        return None;
    }
    let year: i32 = text[0..4].parse().ok()?;
    let month = Month::try_from(text[5..7].parse::<u8>().ok()?).ok()?;
    let day: u8 = text[8..10].parse().ok()?;
    let hour: u8 = text[11..13].parse().ok()?;
    let minute: u8 = text[14..16].parse().ok()?;
    let (second, fraction) = match text[16..].strip_prefix(':') {
        Some(after_colon) if after_colon.len() >= 2 => {
            (after_colon[..2].parse::<u8>().ok()?, &after_colon[2..])
        }
        Some(_) => return None,
        None => (0, &text[16..]),
    };
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let nanos = parse_fraction(fraction)? * NANOS_PER_MICRO;
    let clock = Time::from_hms_nano(hour, minute, second, nanos).ok()?;
    Some(PrimitiveDateTime::new(date, clock))
}

/// Parse an optional `.ffffff` fraction the way Python keeps microseconds.
fn parse_fraction(text: &str) -> Option<u32> {
    let digits = match text.strip_prefix('.') {
        Some(digits) => digits,
        None if text.is_empty() => return Some(0),
        None => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut micros = 0_u32;
    for index in 0..6 {
        micros *= 10;
        if let Some(byte) = digits.as_bytes().get(index) {
            micros += u32::from(byte - b'0');
        }
    }
    Some(micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(finished_at: &str) -> String {
        json!({ "finished_at": finished_at, "health": "idle" }).to_string()
    }

    fn decide(now: &str, state_text: Option<&str>) -> Value {
        let request = json!({ "now": now, "state_text": state_text });
        handle(request).expect("valid request")
    }

    #[test]
    fn window_is_pinned_to_four_minutes() {
        assert_eq!(MIN_TICK_GAP.whole_seconds(), 240);
        assert_eq!(MIN_TICK_GAP, Duration::minutes(4));
    }

    #[test]
    fn equal_timestamps_coalesce() {
        let result = decide(
            "2026-11-12T18:00:00+00:00",
            Some(&state("2026-11-12T18:00:00+00:00")),
        );
        assert_eq!(result["health"], json!("coalesced"));
        assert_eq!(result["todo_started"], json!(0));
        assert_eq!(
            result["previous_finished_at"],
            json!("2026-11-12T18:00:00+00:00")
        );
    }

    #[test]
    fn just_below_the_window_coalesces_and_exactly_the_window_does_not() {
        let below = decide(
            "2026-11-12T18:04:00+00:00",
            Some(&state("2026-11-12T18:00:00.000001+00:00")),
        );
        assert_eq!(below["reason"], json!("previous_tick_finished_recently"));
        let at = decide(
            "2026-11-12T18:04:00+00:00",
            Some(&state("2026-11-12T18:00:00+00:00")),
        );
        assert!(at.is_null());
    }

    #[test]
    fn future_and_naive_timestamps_do_not_coalesce() {
        assert!(decide(
            "2026-11-12T18:00:00+00:00",
            Some(&state("2026-11-12T18:00:01+00:00"))
        )
        .is_null());
        assert!(decide(
            "2026-11-12T18:00:00+00:00",
            Some(&state("2026-11-12T18:00:00"))
        )
        .is_null());
    }

    #[test]
    fn offsets_are_compared_absolutely_and_the_text_is_preserved() {
        let result = decide(
            "2026-11-12T09:02:00Z",
            Some(&state("2026-11-12T18:00:00+09:00")),
        );
        assert_eq!(
            result["previous_finished_at"],
            json!("2026-11-12T18:00:00+09:00")
        );
    }

    #[test]
    fn unreadable_state_does_not_coalesce() {
        assert!(decide("2026-11-12T18:00:00+00:00", None).is_null());
        assert!(decide("2026-11-12T18:00:00+00:00", Some("not json")).is_null());
        assert!(decide("2026-11-12T18:00:00+00:00", Some("null")).is_null());
        assert!(decide("2026-11-12T18:00:00+00:00", Some("[]")).is_null());
        assert!(decide(
            "2026-11-12T18:00:00+00:00",
            Some(r#"{"finished_at": 1731434400}"#)
        )
        .is_null());
    }

    #[test]
    fn a_bad_now_is_an_invalid_request() {
        let request = json!({
            "now": "2026-11-12T18:00:00",
            "state_text": state("2026-11-12T18:00:00+00:00"),
        });
        let err = handle(request).expect_err("naive now is rejected");
        assert_eq!(err.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
    }

    #[test]
    fn python_datetime_shapes() {
        // Shapes Python's `datetime.fromisoformat` accepts for these fixtures.
        for text in [
            "2026-11-12 18:00:00+00:00",
            "2026-11-12T18:00:00+0900",
            "2026-11-12T18:00:00+09",
            "2026-11-12T18:00+00:00",
            "2026-11-12T18:00:00.123456789+00:00",
            "2026-11-12T18:00:00Z",
        ] {
            assert!(parse_timestamp(text).is_some(), "should accept {text}");
        }
        // Lowercase `z` and naive text are not part of that set here.
        for text in [
            "2026-11-12T18:00:00z",
            "2026-11-12T18:00:00",
            "2026-13-12T18:00:00+00:00",
            "2026-11-12T25:00:00+00:00",
            "2026-11-12T18:00:00+00:00 ",
            "x",
        ] {
            assert!(parse_timestamp(text).is_none(), "should reject {text}");
        }
        assert_eq!(
            parse_timestamp("2026-11-12T18:00:00.123456789+00:00").map(|value| value.nanosecond()),
            Some(123_456_000)
        );
    }
}
