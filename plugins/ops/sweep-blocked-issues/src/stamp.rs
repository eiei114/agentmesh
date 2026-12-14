//! Timestamp adapter for the blocked-sweep wire format.
//!
//! Python reads every run and attempt timestamp through `lane_health.parse`,
//! which is `datetime.fromisoformat(str(value).replace("Z", "+00:00"))`. This
//! module reduces the spellings that parser accepts to a comparable instant, the
//! wall-clock value Python keeps, and whether the text carried a UTC offset, so
//! the port can reproduce `>=`, the `TypeError` Python raises when a naive and an
//! aware value are compared, and `datetime.isoformat()` for the `stamp` op.
//! Unparsable input yields `None`, exactly where Python raises `ValueError`.

use time::{Date, Month, Weekday};

const UNIX_EPOCH_JULIAN_DAY: i128 = 2_440_588;
const MICROS_PER_SECOND: i128 = 1_000_000;
const SECONDS_PER_DAY: i128 = 86_400;
const MICROS_PER_DAY: i128 = SECONDS_PER_DAY * MICROS_PER_SECOND;
const MICROS_PER_HOUR: i128 = 3_600 * MICROS_PER_SECOND;
const MICROS_PER_MINUTE: i128 = 60 * MICROS_PER_SECOND;
/// Python rejects an offset that is not strictly smaller than one day.
const MAX_OFFSET_MICROS: i128 = MICROS_PER_DAY;

/// One parsed timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// Microseconds from 1970-01-01T00:00:00 UTC, offset already applied.
    pub micros: i128,
    /// The wall-clock value the text spelled, before the offset is applied.
    pub wall_micros: i128,
    /// The offset the text carried, in microseconds, or `None` for a naive value.
    pub offset_micros: Option<i128>,
}

impl Stamp {
    /// Whether Python would report a `tzinfo` for this value.
    pub(crate) fn aware(self) -> bool {
        self.offset_micros.is_some()
    }

    /// Python's `>=` over `datetime` values.
    ///
    /// Returns `None` where Python raises `TypeError`: one value naive, the
    /// other aware. Refusing instead of guessing keeps a controller decision
    /// from being invented out of a shape Python refuses to compare.
    pub(crate) fn at_or_after(self, earlier: Self) -> Option<bool> {
        (self.aware() == earlier.aware()).then_some(self.micros >= earlier.micros)
    }

    /// `datetime.min` with `timezone.utc`, the value `stamp` falls back to.
    pub(crate) const fn utc_minimum() -> Self {
        // 0001-01-01 is 719_162 days before the Unix epoch.
        const DAYS: i128 = -719_162;
        Self {
            micros: DAYS * MICROS_PER_DAY,
            wall_micros: DAYS * MICROS_PER_DAY,
            offset_micros: Some(0),
        }
    }

    /// Python's `datetime.isoformat()` for this value.
    pub(crate) fn isoformat(self) -> String {
        let wall = self.wall_micros;
        let days = wall.div_euclid(MICROS_PER_DAY);
        let rest = wall.rem_euclid(MICROS_PER_DAY);
        let (year, month, day) = civil(days);
        let seconds = rest / MICROS_PER_SECOND;
        let micros = rest % MICROS_PER_SECOND;
        let (hour, minute, second) = (seconds / 3_600, (seconds / 60) % 60, seconds % 60);
        let mut out = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
        if micros != 0 {
            out.push_str(&format!(".{micros:06}"));
        }
        let Some(offset) = self.offset_micros else {
            return out;
        };
        let sign = if offset < 0 { '-' } else { '+' };
        let magnitude = offset.abs();
        let (offset_hour, offset_minute, offset_second, offset_micros) = (
            magnitude / MICROS_PER_HOUR,
            (magnitude / MICROS_PER_MINUTE) % 60,
            (magnitude / MICROS_PER_SECOND) % 60,
            magnitude % MICROS_PER_SECOND,
        );
        out.push_str(&format!("{sign}{offset_hour:02}:{offset_minute:02}"));
        if offset_second != 0 || offset_micros != 0 {
            out.push_str(&format!(":{offset_second:02}"));
            if offset_micros != 0 {
                out.push_str(&format!(".{offset_micros:06}"));
            }
        }
        out
    }
}

/// Calendar date for a count of days since the Unix epoch.
fn civil(days: i128) -> (i32, u8, u8) {
    let julian = days + UNIX_EPOCH_JULIAN_DAY;
    let date = i32::try_from(julian)
        .ok()
        .and_then(|value| Date::from_julian_day(value).ok());
    date.map_or((1, 1, 1), |date| {
        (date.year(), u8::from(date.month()), date.day())
    })
}

/// Parse the controller's ISO-8601 spelling, or `None` where Python raises.
pub(crate) fn parse(raw: &str) -> Option<Stamp> {
    // `lane_health.parse` replaces every `Z` before calling `fromisoformat`.
    let normalized = raw.replace('Z', "+00:00");
    let (date_text, remainder) = split_date(&normalized)?;
    let date = date(date_text)?;
    let (time, offset) = match remainder {
        "" => ((0, 0, 0, 0), None),
        _ => {
            // Python skips exactly one date/time separator character.
            let mut chars = remainder.chars();
            chars.next()?;
            split_offset(chars.as_str())?
        }
    };
    let (hour, minute, second, micros) = time;
    let mut date = date;
    let mut time_micros = i128::from(hour) * MICROS_PER_HOUR
        + i128::from(minute) * MICROS_PER_MINUTE
        + i128::from(second) * MICROS_PER_SECOND
        + i128::from(micros);
    if (hour, minute, second, micros) == (24, 0, 0, 0) {
        date = date.next_day()?;
        time_micros = 0;
    } else if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if !(1..=9999).contains(&date.year()) {
        return None;
    }
    let days = i128::from(date.to_julian_day()) - UNIX_EPOCH_JULIAN_DAY;
    let wall_micros = days * MICROS_PER_DAY + time_micros;
    match offset {
        None => Some(Stamp {
            micros: wall_micros,
            wall_micros,
            offset_micros: None,
        }),
        Some(offset) if offset.abs() >= MAX_OFFSET_MICROS => None,
        Some(offset) => Some(Stamp {
            micros: wall_micros - offset,
            wall_micros,
            offset_micros: Some(offset),
        }),
    }
}

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_u32, |value, byte| {
        value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))
    })
}

/// Split the date from the rest at the date's own length.
///
/// Python accepts `YYYY-MM-DD` and `YYYYMMDD` calendar dates plus the
/// `YYYY-Www[-D]` and `YYYYWww[D]` week dates. A week date without a weekday
/// is Monday, like `date.fromisocalendar`.
fn split_date(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    digits(bytes.get(..4)?)?;
    let at = |index: usize| bytes.get(index).copied();
    match at(4) {
        Some(b'-') if at(5) == Some(b'W') && digits(bytes.get(6..8)?).is_some() => {
            let length = if at(8) == Some(b'-') && digits(bytes.get(9..10)?).is_some() {
                10
            } else {
                8
            };
            Some(text.split_at(length))
        }
        Some(b'-') if at(7) == Some(b'-') => {
            digits(bytes.get(5..7)?)?;
            digits(bytes.get(8..10)?)?;
            Some(text.split_at(10))
        }
        Some(b'W') if digits(bytes.get(5..7).unwrap_or(&[])).is_some() => {
            let length = if digits(bytes.get(7..8).unwrap_or(&[])).is_some() {
                8
            } else {
                7
            };
            Some(text.split_at(length))
        }
        _ => {
            digits(bytes.get(..8)?)?;
            Some(text.split_at(8))
        }
    }
}

fn date(text: &str) -> Option<Date> {
    let bytes = text.as_bytes();
    let year = digits(bytes.get(..4)?)?;
    let (month, day) = if let Some(at) = bytes.iter().position(|byte| *byte == b'W') {
        let week = digits(bytes.get(at + 1..at + 3)?)?;
        return week_date(year, week, &text[at + 3..]);
    } else if text.len() == 10 {
        (digits(bytes.get(5..7)?)?, digits(bytes.get(8..10)?)?)
    } else {
        (digits(bytes.get(4..6)?)?, digits(bytes.get(6..8)?)?)
    };
    Date::from_calendar_date(
        i32::try_from(year).ok()?,
        Month::try_from(u8::try_from(month).ok()?).ok()?,
        u8::try_from(day).ok()?,
    )
    .ok()
}

/// `after_week` is whatever followed the two week digits: empty for a whole
/// week (Monday), or a separator plus one weekday digit.
fn week_date(year: u32, week: u32, after_week: &str) -> Option<Date> {
    let day = after_week.trim_start_matches('-');
    let weekday = match day {
        "" => Weekday::Monday,
        "1" => Weekday::Monday,
        "2" => Weekday::Tuesday,
        "3" => Weekday::Wednesday,
        "4" => Weekday::Thursday,
        "5" => Weekday::Friday,
        "6" => Weekday::Saturday,
        "7" => Weekday::Sunday,
        _ => return None,
    };
    Date::from_iso_week_date(i32::try_from(year).ok()?, u8::try_from(week).ok()?, weekday).ok()
}

/// Wall-clock fields: hour, minute, second, microsecond.
type Clock = (u8, u8, u8, u32);

/// Split the clock from an optional offset, then parse both.
fn split_offset(text: &str) -> Option<(Clock, Option<i128>)> {
    let (clock_text, offset_text) = match text.find(['+', '-']) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    };
    let time = clock(clock_text)?;
    if offset_text.is_empty() {
        return Some((time, None));
    }
    let (sign, rest) = offset_text.split_at(1);
    let (hour, minute, second, micros) = clock(rest)?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let magnitude = i128::from(hour) * MICROS_PER_HOUR
        + i128::from(minute) * MICROS_PER_MINUTE
        + i128::from(second) * MICROS_PER_SECOND
        + i128::from(micros);
    // `-00:00` is UTC, so a zero magnitude is positive whichever sign wrote it.
    let signed = if sign == "-" && magnitude != 0 {
        -magnitude
    } else {
        magnitude
    };
    Some((time, Some(signed)))
}

fn clock(text: &str) -> Option<Clock> {
    let (body, fraction) = text
        .split_once(['.', ','])
        .map_or((text, None), |(body, fraction)| (body, Some(fraction)));
    let bytes = body.as_bytes();
    let pair = |at: usize| digits(bytes.get(at..at + 2)?);
    let colon = |at: usize| bytes.get(at) == Some(&b':');
    let (hour, minute, second, has_seconds) = match bytes.len() {
        2 => (pair(0)?, 0, 0, false),
        4 => (pair(0)?, pair(2)?, 0, false),
        5 if colon(2) => (pair(0)?, pair(3)?, 0, false),
        6 => (pair(0)?, pair(2)?, pair(4)?, true),
        8 if colon(2) && colon(5) => (pair(0)?, pair(3)?, pair(6)?, true),
        _ => return None,
    };
    let micros = match fraction {
        None => 0,
        Some(fraction) => {
            if !has_seconds || fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let kept = fraction.len().min(6);
            fraction[..kept].parse::<u32>().ok()? * 10_u32.pow(6 - kept as u32)
        }
    };
    Some((
        u8::try_from(hour).ok()?,
        u8::try_from(minute).ok()?,
        u8::try_from(second).ok()?,
        micros,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aware(text: &str) -> Option<i128> {
        parse(text)
            .filter(|stamp| stamp.aware())
            .map(|stamp| stamp.micros)
    }

    #[test]
    fn reads_the_wire_format() {
        let stamp = parse("2026-11-18T13:00:00Z").unwrap();
        assert!(stamp.aware());
        assert_eq!(stamp, parse("2026-11-18T13:00:00+00:00").unwrap());
        assert_eq!(
            parse("2026-11-18T12:00:00+09:00").unwrap().micros,
            parse("2026-11-18T03:00:00+00:00").unwrap().micros,
        );
        assert_eq!(
            aware("2026-11-18 12:00:00+00:00"),
            aware("2026-11-18T12:00:00+00:00")
        );
        assert_eq!(
            aware("20261118T120000+0000"),
            aware("2026-11-18T12:00:00+00:00")
        );
    }

    #[test]
    fn keeps_naive_values_naive() {
        assert!(!parse("2026-11-18T12:00:00").unwrap().aware());
        assert!(!parse("2026-11-18").unwrap().aware());
        assert_eq!(
            parse("2026-11-18").unwrap().micros,
            parse("2026-11-18T00:00:00").unwrap().micros
        );
        assert_eq!(
            parse("2026-11-18T12").unwrap().micros,
            parse("2026-11-18T12:00:00").unwrap().micros
        );
    }

    #[test]
    fn reads_week_dates() {
        assert_eq!(
            parse("2026-W47").unwrap().micros,
            parse("2026-11-16").unwrap().micros
        );
        assert_eq!(
            parse("2026-W47-3").unwrap().micros,
            parse("2026-11-18").unwrap().micros
        );
        assert_eq!(parse("2026-W47-8"), None);
        assert_eq!(parse("2026-W473"), None);
    }

    #[test]
    fn rejects_what_python_rejects() {
        for text in [
            "not-a-timestamp",
            "None",
            "",
            "2026-11-18T12:00:00z",
            "2026-11-18T12:60:00+00:00",
            "2026-11-18T12:00:60+00:00",
            "2026-11-18T24:01:00+00:00",
            "2026-11-18T12:00:00+24:00",
            "0000-01-01T00:00:00",
            "2026-02-30T00:00:00Z",
            "2026-11-18T12:00:00.",
            " 2026-11-18T12:00:00+00:00",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn truncates_fractions_to_microseconds() {
        assert_eq!(
            aware("2026-11-18T12:00:00.123456789+00:00"),
            aware("2026-11-18T12:00:00.123456+00:00")
        );
        assert_eq!(
            aware("2026-11-18T12:00:00,5+00:00"),
            aware("2026-11-18T12:00:00.500000+00:00")
        );
    }

    #[test]
    fn moves_hour_twenty_four_to_the_next_day() {
        assert_eq!(
            aware("2026-11-18T24:00:00+00:00"),
            aware("2026-11-19T00:00:00+00:00")
        );
        let stamp = parse("2026-11-18T24:00:00+00:00").unwrap();
        assert_eq!(stamp.isoformat(), "2026-11-19T00:00:00+00:00");
    }

    #[test]
    fn compares_only_values_python_can_compare() {
        let aware_early = parse("2026-11-18T12:00:00+00:00").unwrap();
        let aware_late = parse("2026-11-18T13:00:00+00:00").unwrap();
        let naive_early = parse("2026-11-18T12:00:00").unwrap();
        assert_eq!(aware_late.at_or_after(aware_early), Some(true));
        assert_eq!(aware_early.at_or_after(aware_late), Some(false));
        assert_eq!(naive_early.at_or_after(aware_early), None);
    }

    #[test]
    fn renders_python_isoformat() {
        assert_eq!(
            parse("2026-11-18T12:00:00+09:00").unwrap().isoformat(),
            "2026-11-18T12:00:00+09:00"
        );
        assert_eq!(
            parse("2026-11-18T12:00:00.500000Z").unwrap().isoformat(),
            "2026-11-18T12:00:00.500000+00:00"
        );
        assert_eq!(
            parse("2026-11-18T12:00:00-05:30").unwrap().isoformat(),
            "2026-11-18T12:00:00-05:30"
        );
        assert_eq!(
            parse("2026-11-18T12:00:00+00:00:01").unwrap().isoformat(),
            "2026-11-18T12:00:00+00:00:01"
        );
        assert_eq!(
            Stamp::utc_minimum().isoformat(),
            "0001-01-01T00:00:00+00:00"
        );
    }
}
