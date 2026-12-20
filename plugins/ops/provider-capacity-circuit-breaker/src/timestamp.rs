//! Python-compatible timestamp handling for the circuit breaker.
//!
//! `parse_dt` mirrors the vault's `_parse_dt`: `datetime.fromisoformat` after
//! every `Z` is rewritten to `+00:00`, a naive value read as JST, the result
//! converted to JST, and any failure (including an out-of-range result) `None`.
//! The calendar and `fromisoformat` grammar below follow the same rules as the
//! `agentmesh-ops-agentmesh-weekly-summary` port.

// ---------------------------------------------------------------------------
// Calendar values
// ---------------------------------------------------------------------------

/// A calendar date, the only part of a timestamp the aggregate consumes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    /// Gregorian year.
    pub year: i32,
    /// Month, 1-12.
    pub month: u8,
    /// Day of month, 1-31, validated against the month and the leap year.
    pub day: u8,
}

impl Date {
    /// Build a date, rejecting a month or day the calendar does not have.
    #[must_use]
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        if day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Parse Python's `date.fromisoformat` extended form, `YYYY-MM-DD`.
    #[must_use]
    pub fn from_iso(text: &str) -> Option<Self> {
        if !text.is_ascii() {
            return None;
        }
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        let year = parse_digits(&bytes[0..4])?;
        let month = parse_digits(&bytes[5..7])?;
        let day = parse_digits(&bytes[8..10])?;
        Self::new(
            i32::try_from(year).ok()?,
            u8::try_from(month).ok()?,
            u8::try_from(day).ok()?,
        )
    }

    /// Python's `date.isoformat()`.
    #[must_use]
    pub fn isoformat(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Python's `iso_week_id(self)` = `f"{iso.year}-W{iso.week:02d}"`.
    #[must_use]
    pub fn iso_week_id(self) -> String {
        let (year, week) = self.iso_year_and_week();
        format!("{year}-W{week:02}")
    }

    fn day_of_year(self) -> i64 {
        let mut days = i64::from(self.day);
        for month in 1..self.month {
            days += i64::from(days_in_month(self.year, month));
        }
        days
    }

    /// Days since 1970-01-01.
    fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// The date `days` days after 1970-01-01, or `None` outside Python's
    /// `date` range (`0001-01-01`..=`9999-12-31`).
    fn from_days_since_epoch(days: i64) -> Option<Self> {
        let (year, month, day) = civil_from_days(days);
        Self::new(year, month, day)
    }

    /// ISO weekday, Monday = 1 … Sunday = 7.
    fn iso_weekday(self) -> i64 {
        // 1970-01-01 was a Thursday.
        let days = days_from_civil(self.year, self.month, self.day);
        (days + 3).rem_euclid(7) + 1
    }

    fn iso_year_and_week(self) -> (i32, i64) {
        let week = (self.day_of_year() - self.iso_weekday() + 10) / 7;
        if week < 1 {
            return (self.year - 1, 52 + i64::from(is_long_year(self.year - 1)));
        }
        let weeks = 52 + i64::from(is_long_year(self.year));
        if week > weeks {
            return (self.year + 1, 1);
        }
        (self.year, week)
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        _ => 28,
    }
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Does this year have 53 ISO weeks? True when January 1 is a Thursday, or a
/// Wednesday in a leap year.
fn is_long_year(year: i32) -> bool {
    let weekday = Date::new(year, 1, 1).map(Date::iso_weekday);
    matches!(weekday, Some(4)) || (is_leap_year(year) && matches!(weekday, Some(3)))
}

/// Days since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of `days_from_civil`, Howard Hinnant's civil calendar algorithm.
fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (
        i32::try_from(year).unwrap_or(i32::MAX),
        u8::try_from(month).unwrap_or(0),
        u8::try_from(day).unwrap_or(0),
    )
}

/// A parsed timestamp: the calendar date plus the written time of day.
///
/// `parse_ts` in Python returns a `datetime`; only `date()` is consumed by the
/// aggregate, so the date is what the parity fixtures compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    /// The date as written, in the timestamp's own offset. A written hour of 24
    /// rolls it forward one day, as Python's constructor does.
    pub date: Date,
    /// Hour, 0-23 after the 24:00 roll.
    pub hour: u8,
    /// Minute, 0-59.
    pub minute: u8,
    /// Second, 0-59.
    pub second: u8,
    /// Microseconds, 0-999_999: Python keeps the first six fractional digits.
    pub microsecond: u32,
    /// The written UTC offset in microseconds, when the text carried one.
    pub offset_microseconds: Option<i64>,
}

/// `datetime.fromisoformat` after the vault's `str(value).replace("Z", "+00:00")`.
///
/// The accepted grammar is `datetime.fromisoformat`'s for a timestamp:
///
/// - a calendar date, extended (`YYYY-MM-DD`) or basic (`YYYYMMDD`), or an ISO
///   week date (`YYYY-Www[-D]`, `YYYYWww[D]`);
/// - one separator character of any kind before the time;
/// - a time in `HH`, `HH:MM[:SS[.ffffff]]` (extended) or `HHMM[SS[.ffffff]]`
///   (basic) form, with `.` or `,` before the fraction;
/// - an optional `+HH`, `+HHMM`, `+HH:MM`, `+HHMMSS` or `+HH:MM:SS` offset with
///   the same optional fraction, under 24 hours in absolute value.
///
/// Unlike a stripping parser, surrounding whitespace is not accepted. A written
/// hour of 24 rolls the date forward one day and requires a zero minute,
/// second and microsecond. Every `Z` is rewritten, so `2026-12-01Z` reaches the
/// parser as `2026-12-01+00:00`, a separator plus a zero time.
#[must_use]
pub fn parse_ts(text: &str) -> Option<Timestamp> {
    if text.is_empty() {
        return None;
    }
    let rewritten = text.replace('Z', "+00:00");
    let text = rewritten.as_str();
    let (date, rest) = parse_iso_date(text)?;
    if rest.is_empty() {
        return Some(Timestamp {
            date,
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
            offset_microseconds: None,
        });
    }
    // `fromisoformat` skips exactly one separator character of any kind.
    let separator = rest.chars().next()?;
    let time_text = &rest[separator.len_utf8()..];
    let (hour, minute, second, microsecond, tail) = parse_time(time_text)?;
    let offset_microseconds = if tail.is_empty() {
        None
    } else {
        Some(parse_offset(tail)?)
    };
    let (date, hour) = if hour == 24 {
        if minute != 0 || second != 0 || microsecond != 0 {
            return None;
        }
        (Date::from_days_since_epoch(date.days_since_epoch() + 1)?, 0)
    } else {
        (date, hour)
    };
    Some(Timestamp {
        date,
        hour,
        minute,
        second,
        microsecond,
        offset_microseconds,
    })
}

/// Parse the date prefix of a timestamp, returning it with the remaining text.
///
/// `date.fromisoformat`'s shapes only: extended or basic calendar dates and ISO
/// week dates. An ordinal date (`YYYY-DDD`) is not an accepted shape there
/// either.
fn parse_iso_date(text: &str) -> Option<(Date, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 7 {
        return None;
    }
    let year = i32::try_from(parse_digits(bytes.get(..4)?)?).ok()?;
    let extended = bytes.get(4) == Some(&b'-');
    let mut index = if extended { 5 } else { 4 };
    if bytes.get(index) == Some(&b'W') {
        index += 1;
        let week = parse_digits(bytes.get(index..index + 2)?)?;
        index += 2;
        let mut weekday = 1_u8;
        // The extended week date keeps a `-` before the weekday; the basic one
        // attaches the digit directly.
        let has_weekday = if extended {
            if bytes.get(index) == Some(&b'-') {
                index += 1;
                true
            } else {
                false
            }
        } else {
            bytes.get(index).is_some_and(u8::is_ascii_digit)
        };
        if has_weekday {
            weekday = u8::try_from(parse_digits(bytes.get(index..index + 1)?)?).ok()?;
            index += 1;
        }
        return Some((date_from_iso_week(year, week, weekday)?, text.get(index..)?));
    }
    let month = u8::try_from(parse_digits(bytes.get(index..index + 2)?)?).ok()?;
    index += 2;
    if extended {
        if bytes.get(index) != Some(&b'-') {
            return None;
        }
        index += 1;
    }
    let day = u8::try_from(parse_digits(bytes.get(index..index + 2)?)?).ok()?;
    index += 2;
    Some((Date::new(year, month, day)?, text.get(index..)?))
}

/// `date.fromisocalendar`: the date of an ISO week and weekday.
fn date_from_iso_week(year: i32, week: u32, weekday: u8) -> Option<Date> {
    let weeks = 52 + u32::from(is_long_year(year));
    if !(1..=weeks).contains(&week) || !(1..=7).contains(&weekday) {
        return None;
    }
    // ISO week 1 holds January 4th, so its Monday is that day's Monday.
    let january_fourth = Date::new(year, 1, 4)?;
    let first_monday = january_fourth.days_since_epoch() - (january_fourth.iso_weekday() - 1);
    let offset = first_monday + i64::from(week - 1) * 7 + i64::from(weekday - 1);
    Date::from_days_since_epoch(offset)
}

/// Parse `HH`, `HH:MM[:SS[.ffffff]]` or `HHMM[SS[.ffffff]]`.
///
/// The separator style is decided by the minute: once a `:` appears before it,
/// the second needs one too, and when it does not, a `:` there is rejected —
/// the two rules `datetime.fromisoformat` applies. A minute, a second and an
/// offset may each be absent, so `09`, `09:00+05:30` and `090000` are all
/// times.
fn parse_time(text: &str) -> Option<(u8, u8, u8, u32, &str)> {
    let bytes = text.as_bytes();
    let hour = parse_digits(bytes.get(..2)?)?;
    if hour > 24 {
        return None;
    }
    let hour = u8::try_from(hour).ok()?;
    let mut index = 2;
    let extended = match bytes.get(index) {
        None => return Some((hour, 0, 0, 0, "")),
        Some(b':') => {
            index += 1;
            true
        }
        Some(byte) if byte.is_ascii_digit() => false,
        // Not a minute: the hour stands alone and the rest is the offset.
        Some(_) => return Some((hour, 0, 0, 0, text.get(index..)?)),
    };
    let minute = u8::try_from(parse_digits(bytes.get(index..index + 2)?)?).ok()?;
    if minute > 59 {
        return None;
    }
    index += 2;
    let has_seconds = if extended {
        if bytes.get(index) == Some(&b':') {
            index += 1;
            true
        } else {
            false
        }
    } else {
        bytes.get(index).is_some_and(u8::is_ascii_digit)
    };
    if !has_seconds {
        return Some((hour, minute, 0, 0, text.get(index..)?));
    }
    let second = u8::try_from(parse_digits(bytes.get(index..index + 2)?)?).ok()?;
    if second > 59 {
        return None;
    }
    index += 2;
    let mut microsecond = 0;
    if matches!(bytes.get(index), Some(b'.' | b',')) {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        let digits = text.get(start..index)?;
        if digits.is_empty() {
            return None;
        }
        microsecond = fraction_to_microseconds(digits);
    }
    Some((hour, minute, second, microsecond, text.get(index..)?))
}

/// Python keeps the first six fractional digits and pads shorter fractions.
fn fraction_to_microseconds(digits: &str) -> u32 {
    let mut micros = 0_u32;
    for (index, byte) in digits.bytes().take(6).enumerate() {
        let digit = u32::from(byte - b'0');
        micros += digit * 10_u32.pow(5 - u32::try_from(index).unwrap_or(0));
    }
    micros
}

/// Parse a written offset into signed microseconds.
///
/// `timezone` requires an offset strictly under 24 hours in absolute value; a
/// fraction is only allowed after the offset's seconds, as in
/// `+05:30:00.5`.
fn parse_offset(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let sign: i64 = match bytes.first()? {
        b'+' => 1,
        // `parse_ts` rewrites a trailing `Z`, and `fromisoformat` takes no
        // other `Z`, so one here is not a valid offset.
        b'-' => -1,
        _ => return None,
    };
    let hours = i64::from(parse_digits(bytes.get(1..3)?)?);
    let mut index = 3;
    let mut minutes = 0_i64;
    let mut seconds = 0_i64;
    let mut microsecond = 0_i64;
    if index < bytes.len() {
        if bytes.get(index) == Some(&b':') {
            index += 1;
        }
        minutes = i64::from(parse_digits(bytes.get(index..index + 2)?)?);
        index += 2;
    }
    if index < bytes.len() {
        if bytes.get(index) == Some(&b':') {
            index += 1;
        }
        seconds = i64::from(parse_digits(bytes.get(index..index + 2)?)?);
        index += 2;
        if matches!(bytes.get(index), Some(b'.' | b',')) {
            index += 1;
            let start = index;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            let digits = text.get(start..index)?;
            if digits.is_empty() {
                return None;
            }
            microsecond = i64::from(fraction_to_microseconds(digits));
        }
    }
    if index != bytes.len() || minutes > 59 || seconds > 59 {
        return None;
    }
    let total = hours * 3_600_000_000 + minutes * 60_000_000 + seconds * 1_000_000 + microsecond;
    if total >= 86_400_000_000 {
        return None;
    }
    Some(sign * total)
}

/// Parse up to four ASCII digits without a sign.
fn parse_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let mut value = 0_u32;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Some(value)
}

// ---------------------------------------------------------------------------
// Instants in JST
// ---------------------------------------------------------------------------

const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_DAY: i64 = 86_400 * MICROS_PER_SECOND;
/// JST is a fixed `+09:00` offset.
pub const JST_OFFSET_MICROS: i64 = 9 * 3_600 * MICROS_PER_SECOND;

/// A point in time, in microseconds since the UNIX epoch (UTC).
///
/// Every value built by this module is within Python's `datetime` range in both
/// UTC and JST, so formatting it never fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant {
    /// Microseconds since 1970-01-01T00:00:00Z.
    pub utc_micros: i64,
}

/// `datetime.min` / `datetime.max` as UTC microseconds.
fn epoch_range() -> (i64, i64) {
    let min = days_from_civil(1, 1, 1) * MICROS_PER_DAY;
    let max = days_from_civil(9999, 12, 31) * MICROS_PER_DAY + MICROS_PER_DAY - 1;
    (min, max)
}

impl Instant {
    /// Build an instant, rejecting anything Python's `datetime` cannot hold in
    /// UTC or in JST (the `OverflowError` that `_parse_dt` swallows).
    #[must_use]
    pub fn new(utc_micros: i64) -> Option<Self> {
        let (min, max) = epoch_range();
        let jst = utc_micros.checked_add(JST_OFFSET_MICROS)?;
        if utc_micros < min || utc_micros > max || jst < min || jst > max {
            return None;
        }
        Some(Self { utc_micros })
    }

    /// `self + timedelta(minutes=minutes)`, or `None` on Python's overflow.
    #[must_use]
    pub fn plus_minutes(self, minutes: i64) -> Option<Self> {
        Self::new(
            self.utc_micros
                .checked_add(minutes.checked_mul(60 * MICROS_PER_SECOND)?)?,
        )
    }

    /// `datetime.isoformat()` of this instant in JST: microseconds only when
    /// non-zero, and always a `+09:00` offset.
    #[must_use]
    pub fn isoformat_jst(self) -> String {
        let local = self.utc_micros + JST_OFFSET_MICROS;
        let days = local.div_euclid(MICROS_PER_DAY);
        let rest = local.rem_euclid(MICROS_PER_DAY);
        let (year, month, day) = civil_from_days(days);
        let seconds = rest / MICROS_PER_SECOND;
        let micros = rest % MICROS_PER_SECOND;
        let mut text = format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        );
        if micros != 0 {
            text.push_str(&format!(".{micros:06}"));
        }
        text.push_str("+09:00");
        text
    }
}

/// The vault's `_parse_dt` for a text: parse, read a naive value as JST, and
/// convert to JST. `None` for an empty text, an invalid text or an overflow.
#[must_use]
pub fn parse_dt(text: &str) -> Option<Instant> {
    let ts = parse_ts(text)?;
    let local = ts.date.days_since_epoch() * MICROS_PER_DAY
        + (i64::from(ts.hour) * 3_600 + i64::from(ts.minute) * 60 + i64::from(ts.second))
            * MICROS_PER_SECOND
        + i64::from(ts.microsecond);
    let offset = ts.offset_microseconds.unwrap_or(JST_OFFSET_MICROS);
    Instant::new(local.checked_sub(offset)?)
}
