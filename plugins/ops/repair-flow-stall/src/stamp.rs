//! One aware `datetime`, as `repair-flow-stall.py`'s `parse_time()` builds it.
//!
//! `parse_time()` returns `datetime.fromisoformat(str(value).replace("Z",
//! "+00:00"))`, with UTC attached to a value that carries no offset. The port
//! keeps the value's own UTC offset instead of normalizing to UTC, because
//! `flow_status()` prints `worked[-1].isoformat()`, which is the wall clock plus
//! the offset the value arrived with (`2026-11-12T06:00:00+05:30` stays
//! `+05:30`).
//!
//! The parser is CPython's ISO grammar. It is the same parser
//! `plugins/ops/workflow-finding-state-common/src/lib.rs` carries; a port PR may
//! only change its own crate, so the offset-preserving variant lives here.

const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_DAY: i128 = 86_400 * MICROS_PER_SECOND;

/// Days from 0001-01-01 to 1970-01-01, as a 1-based ordinal offset.
const ORDINAL_EPOCH_OFFSET: i128 = 719_163;

/// `datetime.min` on the microsecond axis this module stores, which counts from
/// the Unix epoch.
const MIN_WALL_MICROS: i128 = -719_162 * MICROS_PER_DAY;

/// One instant with the UTC offset it was written with, at Python's
/// microsecond resolution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    wall_micros: i128,
    offset_micros: i64,
}

impl Stamp {
    /// `datetime.min.replace(tzinfo=timezone.utc)`: Python's fallback when a
    /// timestamp cannot be read. Its `isoformat()` is
    /// `0001-01-01T00:00:00+00:00`.
    pub const MIN: Self = Self {
        wall_micros: MIN_WALL_MICROS,
        offset_micros: 0,
    };

    /// Parse the spellings `datetime.fromisoformat` accepts. A value without an
    /// offset is read as UTC, exactly as `parse_time()` attaches `timezone.utc`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        // `_sanitize_isoformat_str` rejects anything shorter than seven
        // characters.
        if text.chars().count() < 7 {
            return None;
        }
        let bytes = text.as_bytes();
        let end = bytes.len();
        let separator = separator_location(bytes, end)?;
        let (year, month, day) = parse_isoformat_date(bytes, separator)?;
        let (year, month, day, seconds_of_day, micros, offset_micros) = if end > separator {
            // Python skips exactly one character, whatever it is.
            let time_start = separator + utf8_char_width(bytes[separator]);
            let (hour, minute, second, micros, offset_micros) =
                parse_isoformat_time(bytes, time_start, end)?;
            let (year, month, day, seconds_of_day) = if hour == 24 {
                // Python rolls the read date forward only for a real month and a
                // day the month contains; every other `24:00` value reaches the
                // constructor as hour 24, which it rejects.
                if !(1..=12).contains(&month) {
                    return None;
                }
                let last_day = days_in_month(year, month);
                if day > last_day {
                    return None;
                }
                // Python reads exactly `24:00:00` as the next midnight.
                if minute != 0 || second != 0 || micros != 0 {
                    return None;
                }
                let (year, month, day) = next_midnight(year, month, day, last_day);
                (year, month, day, 0)
            } else {
                if hour > 23 || minute > 59 || second > 59 {
                    return None;
                }
                (year, month, day, hour * 3600 + minute * 60 + second)
            };
            (
                year,
                month,
                day,
                seconds_of_day,
                micros,
                offset_micros.unwrap_or(0),
            )
        } else {
            (year, month, day, 0, 0, 0)
        };
        check_date_args(year, month, day)?;
        let wall_micros = i128::from(days_from_civil(year, month, day)) * MICROS_PER_DAY
            + i128::from(seconds_of_day) * MICROS_PER_SECOND
            + i128::from(micros);
        Some(Self {
            wall_micros,
            offset_micros,
        })
    }

    /// Microseconds since the Unix epoch, so two values compare like Python's
    /// aware datetimes.
    #[must_use]
    pub fn instant(self) -> i128 {
        self.wall_micros - i128::from(self.offset_micros)
    }

    /// Microseconds from `other` to `self`, as `self - other` on datetimes.
    #[must_use]
    pub fn since(self, other: Self) -> i128 {
        self.instant() - other.instant()
    }

    /// `self + timedelta`: the offset is unchanged, so the wall clock moves by
    /// exactly `delta`, as Python's aware arithmetic does.
    #[must_use]
    pub fn shift_micros(self, delta: i128) -> Self {
        Self {
            wall_micros: self.wall_micros + delta,
            offset_micros: self.offset_micros,
        }
    }

    /// `datetime.isoformat()`: the wall clock, its fraction when non-zero, and
    /// the offset.
    #[must_use]
    pub fn isoformat(self) -> String {
        let days = self.wall_micros.div_euclid(MICROS_PER_DAY);
        let in_day = self.wall_micros.rem_euclid(MICROS_PER_DAY);
        let (year, month, day) = civil_from_days(days);
        let seconds = in_day / MICROS_PER_SECOND;
        let micros = in_day % MICROS_PER_SECOND;
        let mut out = format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds % 3600) / 60,
            seconds % 60
        );
        if micros != 0 {
            out.push_str(&format!(".{micros:06}"));
        }
        out.push_str(&offset_text(self.offset_micros));
        out
    }
}

/// `timezone.isoformat()`: `+HH:MM`, with `:SS` and a fraction only when the
/// offset holds them.
fn offset_text(offset_micros: i64) -> String {
    if offset_micros == 0 {
        return "+00:00".to_owned();
    }
    let sign = if offset_micros < 0 { '-' } else { '+' };
    let magnitude = offset_micros.unsigned_abs();
    let seconds = magnitude / 1_000_000;
    let micros = magnitude % 1_000_000;
    let mut out = format!("{sign}{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60);
    if !seconds.is_multiple_of(60) || micros != 0 {
        out.push_str(&format!(":{:02}", seconds % 60));
    }
    if micros != 0 {
        out.push_str(&format!(".{micros:06}"));
    }
    out
}

/// Bytes the character starting at `lead` occupies in UTF-8.
fn utf8_char_width(lead: u8) -> usize {
    if lead & 0x80 == 0 {
        1
    } else {
        match lead & 0xf0 {
            0xe0 => 3,
            0xf0 => 4,
            _ => 2,
        }
    }
}

/// `_find_isoformat_datetime_separator`: where the date ends and the date/time
/// separator begins, or `None` where Python finds no valid layout.
fn separator_location(bytes: &[u8], len: usize) -> Option<usize> {
    if len == 7 {
        return Some(7);
    }
    if bytes.get(4) == Some(&b'-') {
        if bytes.get(5) == Some(&b'W') {
            if len < 8 {
                return None;
            }
            if len > 8 && bytes[8] == b'-' {
                if len == 9 {
                    return None;
                }
                if len > 10 && is_digit(bytes[10]) {
                    return Some(8);
                }
                return Some(10);
            }
            return Some(8);
        }
        return Some(10);
    }
    if bytes.get(4) == Some(&b'W') {
        let mut index = 7;
        while index < len && is_digit(bytes[index]) {
            index += 1;
        }
        if index < 9 {
            return Some(index);
        }
        return Some(if index % 2 == 0 { 7 } else { 8 });
    }
    Some(8)
}

/// `parse_isoformat_date`: `YYYY-MM-DD`, `YYYYMMDD`, and the ISO week forms,
/// with consistent separators, ending exactly at `end`.
fn parse_isoformat_date(bytes: &[u8], end: usize) -> Option<(i64, i64, i64)> {
    let (year, mut position) = parse_digits(bytes, 0, 4)?;
    let uses_separator = bytes.get(position) == Some(&b'-');
    if uses_separator {
        position += 1;
    }
    if bytes.get(position) == Some(&b'W') {
        position += 1;
        let (iso_week, after) = parse_digits(bytes, position, 2)?;
        position = after;
        let iso_day = if position < end {
            if uses_separator {
                if bytes.get(position) != Some(&b'-') {
                    return None;
                }
                position += 1;
            }
            let (day, after) = parse_digits(bytes, position, 1)?;
            position = after;
            day
        } else {
            1
        };
        if position != end {
            return None;
        }
        let (year, month, day) = iso_to_ymd(year, iso_week, iso_day)?;
        check_date_args(year, month, day)?;
        return Some((year, month, day));
    }
    let (month, after) = parse_digits(bytes, position, 2)?;
    position = after;
    if uses_separator {
        if bytes.get(position) != Some(&b'-') {
            return None;
        }
        position += 1;
    }
    let (day, after) = parse_digits(bytes, position, 2)?;
    position = after;
    if position != end {
        return None;
    }
    // The calendar date is returned unchecked: Python validates it after the
    // `24:00` rollover, which needs the raw day.
    Some((year, month, day))
}

/// `parse_isoformat_time`: the time components plus an optional offset.
fn parse_isoformat_time(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Option<(i64, i64, i64, i64, Option<i64>)> {
    let mut tzinfo = start;
    while tzinfo < end {
        if matches!(bytes[tzinfo], b'Z' | b'+' | b'-') {
            break;
        }
        tzinfo += 1;
    }
    let (hour, minute, second, micros, leftover) = parse_hh_mm_ss_ff(bytes, start, tzinfo)?;
    if tzinfo == end {
        if leftover {
            return None;
        }
        return Some((hour, minute, second, micros, None));
    }
    if bytes[tzinfo] == b'Z' {
        if tzinfo + 1 != end {
            return None;
        }
        return Some((hour, minute, second, micros, Some(0)));
    }
    let sign: i128 = if bytes[tzinfo] == b'-' { -1 } else { 1 };
    let (tz_hour, tz_minute, tz_second, tz_micros, tz_leftover) =
        parse_hh_mm_ss_ff(bytes, tzinfo + 1, end)?;
    if tz_leftover {
        return None;
    }
    let total = (i128::from(tz_hour) * 3600 + i128::from(tz_minute) * 60 + i128::from(tz_second))
        * MICROS_PER_SECOND
        + i128::from(tz_micros);
    // `timezone()` only accepts offsets strictly inside one day.
    if total >= MICROS_PER_DAY {
        return None;
    }
    i64::try_from(total * sign)
        .ok()
        .map(|offset| (hour, minute, second, micros, Some(offset)))
}

/// `parse_hh_mm_ss_ff`: `[HH[:?MM[:?SS[.ffffff]]]]`, where the components are
/// either all separated or all bare. Returns the leftover flag: true when the
/// time stopped before `end`, which is how Python consumes the single character
/// in front of an offset.
fn parse_hh_mm_ss_ff(bytes: &[u8], start: usize, end: usize) -> Option<(i64, i64, i64, i64, bool)> {
    let mut values = [0_i64; 3];
    let mut position = start;
    let mut has_separator = true;
    for index in 0..3 {
        let (value, after) = parse_digits(bytes, position, 2)?;
        values[index] = value;
        position = after;
        let separator = bytes.get(position).copied().unwrap_or(0);
        position += 1;
        if index == 0 {
            has_separator = separator == b':';
        }
        if separator == b'.' || separator == b',' {
            if index < 2 || position >= end {
                return None;
            }
            break;
        }
        if position >= end {
            return Some((values[0], values[1], values[2], 0, separator != 0));
        }
        if has_separator && separator == b':' {
            if index == 2 {
                return None;
            }
        } else if has_separator {
            return None;
        } else {
            position -= 1;
        }
    }
    let remaining = end.saturating_sub(position);
    let to_parse = remaining.min(6);
    if to_parse == 0 {
        return None;
    }
    let (mut micros, after) = parse_digits(bytes, position, to_parse)?;
    position = after;
    if to_parse < 6 {
        const CORRECTION: [i64; 5] = [100_000, 10_000, 1_000, 100, 10];
        micros *= CORRECTION[to_parse - 1];
    }
    while bytes.get(position).is_some_and(u8::is_ascii_digit) {
        position += 1;
    }
    Some((
        values[0],
        values[1],
        values[2],
        micros,
        position != bytes.len(),
    ))
}

/// `iso_to_ymd`: the calendar date an ISO year, week and weekday names.
fn iso_to_ymd(iso_year: i64, iso_week: i64, iso_day: i64) -> Option<(i64, i64, i64)> {
    if !(1..=9999).contains(&iso_year) {
        return None;
    }
    if !(1..=53).contains(&iso_week) {
        return None;
    }
    // 0 is Monday. ISO years have 53 weeks only when they start on a Thursday,
    // or on a Wednesday of a leap year.
    let first_weekday = weekday(iso_year, 1, 1);
    if iso_week == 53 && !(first_weekday == 3 || (first_weekday == 2 && is_leap(iso_year))) {
        return None;
    }
    if !(1..=7).contains(&iso_day) {
        return None;
    }
    // `iso_week1_monday`: the Monday that starts ISO week 1.
    let mut week_one_monday = ymd_to_ord(iso_year, 1, 1) - first_weekday;
    if first_weekday > 3 {
        week_one_monday += 7;
    }
    let ordinal = week_one_monday + (iso_week - 1) * 7 + iso_day - 1;
    let days = i128::from(ordinal) - ORDINAL_EPOCH_OFFSET;
    let (year, month, day) = civil_from_days(days);
    Some((year as i64, month as i64, day as i64))
}

fn ymd_to_ord(year: i64, month: i64, day: i64) -> i64 {
    days_from_civil(year, month, day) + 719_163
}

fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (ymd_to_ord(year, month, day) + 6).rem_euclid(7)
}

fn check_date_args(year: i64, month: i64, day: i64) -> Option<()> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    (1..=days_in_month(year, month))
        .contains(&day)
        .then_some(())
}

/// Python's `24:00` rollover for an in-range month and a day the month holds.
fn next_midnight(year: i64, month: i64, day: i64, last_day: i64) -> (i64, i64, i64) {
    let mut day = day + 1;
    let mut month = month;
    let mut year = year;
    if day > last_day {
        day = 1;
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }
    (year, month, day)
}

fn is_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Proleptic Gregorian date for days since 1970-01-01.
fn civil_from_days(days: i128) -> (i128, i128, i128) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i128::from(month <= 2);
    (year, month, day)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(year) => 29,
        _ => 28,
    }
}

/// Exactly `count` ASCII digits at `start`, and the position after them.
fn parse_digits(bytes: &[u8], start: usize, count: usize) -> Option<(i64, usize)> {
    let digits = bytes.get(start..start.checked_add(count)?)?;
    let mut value = 0_i64;
    for byte in digits {
        if !is_digit(*byte) {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
    }
    Some((value, start + count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_offset_isoformat_prints() {
        let cases = [
            ("2026-11-12T06:00:00Z", "2026-11-12T06:00:00+00:00"),
            ("2026-11-12T06:00:00", "2026-11-12T06:00:00+00:00"),
            ("2026-11-12T06:00:00+05:30", "2026-11-12T06:00:00+05:30"),
            ("2026-11-12 06:00:00+0900", "2026-11-12T06:00:00+09:00"),
            (
                "2026-11-12T06:00:00.120000+00:00",
                "2026-11-12T06:00:00.120000+00:00",
            ),
            (
                "2026-11-12T06:00:00+05:30:15.5",
                "2026-11-12T06:00:00+05:30:15.500000",
            ),
            ("20261112T060000Z", "2026-11-12T06:00:00+00:00"),
            ("2026-W46-4T06:00:00Z", "2026-11-12T06:00:00+00:00"),
        ];
        for (text, expected) in cases {
            assert_eq!(
                Stamp::parse(text).map(Stamp::isoformat).as_deref(),
                Some(expected),
                "{text}"
            );
        }
    }

    #[test]
    fn rejects_what_python_rejects() {
        for text in [
            "",
            "2026",
            "not a timestamp",
            "2026-13-01T00:00:00",
            "2026-11-12T24:30:00",
            "2026-11-12T06:00:00+24:00",
        ] {
            assert_eq!(Stamp::parse(text), None, "{text}");
        }
    }

    #[test]
    fn instant_orders_across_offsets() {
        let utc = Stamp::parse("2026-11-12T06:00:00Z").unwrap();
        let jst = Stamp::parse("2026-11-12T15:00:00+09:00").unwrap();
        assert_eq!(utc.instant(), jst.instant());
        assert_eq!(utc.since(jst), 0);
        assert_eq!(Stamp::MIN.isoformat(), "0001-01-01T00:00:00+00:00");
    }
}
