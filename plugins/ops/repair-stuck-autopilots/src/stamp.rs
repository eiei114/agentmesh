//! `datetime.fromisoformat` for aware timestamps, at microsecond resolution.
//!
//! `parse_time()` in the Python module replaces `Z` with `+00:00` and calls
//! `datetime.fromisoformat`. Only the timestamp's instant is used (cooldown
//! arithmetic), so this returns microseconds since the Unix epoch. A value
//! without an offset is naive and reads as `None`, as the port contract says.
//!
//! Accepted spellings: `YYYY-MM-DD` or `YYYYMMDD`, one separator character,
//! `HH`, `HH:MM`, `HH:MM:SS[.f+]` or the compact `HHMM[SS[.f+]]` time, then
//! `+HH`, `+HH:MM`, `+HH:MM:SS[.f+]`, `+HHMM` or `+HHMMSS`. ISO week dates
//! and `24:00` are not read.

use serde_json::Value;
use time::{Date, Month};

use crate::pyval::py_str;

const UNIX_EPOCH_JULIAN_DAY: i64 = 2_440_588;
const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_DAY: i128 = 86_400 * MICROS_PER_SECOND;

/// `parse_time(value)` as microseconds since the Unix epoch.
pub fn parse_time(value: &Value) -> Option<i128> {
    parse_text(&py_str(value).replace('Z', "+00:00"))
}

fn digits(bytes: &[u8], at: usize, count: usize) -> Option<(i64, usize)> {
    let slice = bytes.get(at..at + count)?;
    if !slice.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = slice
        .iter()
        .fold(0_i64, |total, digit| total * 10 + i64::from(digit - b'0'));
    Some((value, at + count))
}

fn parse_text(text: &str) -> Option<i128> {
    if text.chars().count() < 7 || !text.is_ascii() {
        // A non-ASCII value is only ever a separator or garbage; the realistic
        // timestamps this reads are ASCII.
        return parse_non_ascii(text);
    }
    parse_ascii(text.as_bytes())
}

/// Python skips exactly one separator character, whatever it is. Support a
/// non-ASCII separator by swapping it for `T` when it is the only non-ASCII
/// character at the separator position.
fn parse_non_ascii(text: &str) -> Option<i128> {
    if text.chars().count() < 7 {
        return None;
    }
    let mut chars: Vec<char> = text.chars().collect();
    let compact = chars.get(4) != Some(&'-');
    let separator = if compact { 8 } else { 10 };
    let slot = chars.get_mut(separator)?;
    if slot.is_ascii() {
        return None;
    }
    *slot = 'T';
    let replaced: String = chars.into_iter().collect();
    if !replaced.is_ascii() {
        return None;
    }
    parse_ascii(replaced.as_bytes())
}

fn parse_ascii(bytes: &[u8]) -> Option<i128> {
    let (year, mut at) = digits(bytes, 0, 4)?;
    let month;
    let day;
    if bytes.get(at) == Some(&b'-') {
        let (parsed_month, next) = digits(bytes, at + 1, 2)?;
        if bytes.get(next) != Some(&b'-') {
            return None;
        }
        let (parsed_day, next) = digits(bytes, next + 1, 2)?;
        month = parsed_month;
        day = parsed_day;
        at = next;
    } else {
        let (parsed_month, next) = digits(bytes, at, 2)?;
        let (parsed_day, next) = digits(bytes, next, 2)?;
        month = parsed_month;
        day = parsed_day;
        at = next;
    }
    if year < 1 {
        return None;
    }
    let date = Date::from_calendar_date(
        i32::try_from(year).ok()?,
        Month::try_from(u8::try_from(month).ok()?).ok()?,
        u8::try_from(day).ok()?,
    )
    .ok()?;
    // A date with nothing after it is naive.
    if at >= bytes.len() {
        return None;
    }
    // Exactly one separator character.
    let rest = &bytes[at + 1..];
    let (seconds_of_day, micros, offset) = parse_time_and_offset(rest)?;
    let days = i64::from(date.to_julian_day()) - UNIX_EPOCH_JULIAN_DAY;
    Some(
        i128::from(days) * MICROS_PER_DAY
            + i128::from(seconds_of_day) * MICROS_PER_SECOND
            + i128::from(micros)
            - offset,
    )
}

fn parse_time_and_offset(bytes: &[u8]) -> Option<(i64, i64, i128)> {
    let offset_at = bytes.iter().position(|b| matches!(b, b'+' | b'-'))?;
    let (time, offset) = bytes.split_at(offset_at);
    let (seconds_of_day, micros) = parse_time_of_day(time)?;
    let offset = parse_offset(offset)?;
    Some((seconds_of_day, micros, offset))
}

fn parse_time_of_day(bytes: &[u8]) -> Option<(i64, i64)> {
    let (hour, mut at) = digits(bytes, 0, 2)?;
    let (mut minute, mut second, mut micros) = (0, 0, 0);
    let coloned = bytes.get(at) == Some(&b':');
    if at < bytes.len() {
        if coloned {
            at += 1;
        }
        let (parsed, next) = digits(bytes, at, 2)?;
        minute = parsed;
        at = next;
        if at < bytes.len() {
            if coloned {
                if bytes.get(at) != Some(&b':') {
                    return None;
                }
                at += 1;
            }
            let (parsed, next) = digits(bytes, at, 2)?;
            second = parsed;
            at = next;
            if at < bytes.len() {
                micros = parse_fraction(&bytes[at..])?;
                at = bytes.len();
            }
        }
    }
    if at != bytes.len() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some((hour * 3600 + minute * 60 + second, micros))
}

/// `.` or `,` then one or more digits; only the first six are kept.
fn parse_fraction(bytes: &[u8]) -> Option<i64> {
    if !matches!(bytes.first(), Some(b'.' | b',')) || bytes.len() < 2 {
        return None;
    }
    let fraction = &bytes[1..];
    if !fraction.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut micros = 0_i64;
    for index in 0..6 {
        micros = micros * 10 + fraction.get(index).map_or(0, |d| i64::from(d - b'0'));
    }
    Some(micros)
}

fn parse_offset(bytes: &[u8]) -> Option<i128> {
    let sign: i128 = if bytes.first()? == &b'-' { -1 } else { 1 };
    let body = &bytes[1..];
    let (hour, mut at) = digits(body, 0, 2)?;
    let (mut minute, mut second, mut micros) = (0, 0, 0);
    let coloned = body.get(at) == Some(&b':');
    if at < body.len() {
        if coloned {
            at += 1;
        }
        let (parsed, next) = digits(body, at, 2)?;
        minute = parsed;
        at = next;
        if at < body.len() {
            if coloned {
                if body.get(at) != Some(&b':') {
                    return None;
                }
                at += 1;
            }
            let (parsed, next) = digits(body, at, 2)?;
            second = parsed;
            at = next;
            if at < body.len() {
                micros = parse_fraction(&body[at..])?;
                at = body.len();
            }
        }
    }
    if at != body.len() || minute > 59 || second > 59 {
        return None;
    }
    let total =
        i128::from(hour * 3600 + minute * 60 + second) * MICROS_PER_SECOND + i128::from(micros);
    // `timezone` needs an offset strictly inside one day.
    if total >= MICROS_PER_DAY {
        return None;
    }
    Some(sign * total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_aware_timestamps() {
        let z = parse_time(&json!("2026-11-08T23:00:00Z")).unwrap();
        let plus = parse_time(&json!("2026-11-09T08:00:00+09:00")).unwrap();
        assert_eq!(z, plus);
        assert_eq!(
            parse_time(&json!("2026-11-08 23:00:00.5+00:00")).unwrap() - z,
            500_000
        );
        assert_eq!(parse_time(&json!("1970-01-01T00:00:00Z")), Some(0));
    }

    #[test]
    fn rejects_naive_and_garbage() {
        for value in [
            json!("2026-11-08"),
            json!("2026-11-08T23:00:00"),
            json!("yesterday"),
            json!(null),
            json!(7),
            json!("2026-13-08T00:00:00Z"),
            json!("2026-11-08T25:00:00Z"),
        ] {
            assert_eq!(parse_time(&value), None, "{value}");
        }
    }
}
