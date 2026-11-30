//! Python `datetime.fromisoformat` parsing for the scheduled work-queue tick.
//!
//! The tick state carries Python's `datetime.isoformat()` text and the port
//! compares it with an explicit timestamp, so the parser has to accept the same
//! forms and reject the same forms. Only the instant comparison is used; no
//! time zone, clock or file is read.

use time::{Date, Month, PrimitiveDateTime, Time, Weekday};

const SECOND: i64 = 1_000_000;
const DAY: i64 = 86_400 * SECOND;

/// One parsed timestamp: Python's local date/time plus its UTC offset.
#[derive(Clone, Copy)]
pub(crate) struct Stamp {
    local: PrimitiveDateTime,
    offset: i64,
    /// Python keeps a naive datetime, which the tick treats as unusable.
    aware: bool,
}

impl Stamp {
    /// The instant in microseconds since the Unix epoch.
    pub(crate) fn instant(self) -> i64 {
        self.local.assume_utc().unix_timestamp() * SECOND + i64::from(self.local.microsecond())
            - self.offset
    }

    pub(crate) const fn is_aware(self) -> bool {
        self.aware
    }
}

fn digits(text: &mut &str, n: usize) -> Option<u32> {
    let prefix = text.get(..n)?;
    if !prefix.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    *text = &text[n..];
    prefix.parse().ok()
}

fn weekday(value: u32) -> Option<Weekday> {
    [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ]
    .get(usize::try_from(value.checked_sub(1)?).ok()?)
    .copied()
}

fn date(text: &mut &str) -> Option<Date> {
    let year = i32::try_from(digits(text, 4)?).ok()?;
    if year == 0 {
        return None;
    }
    let extended = text.starts_with('-');
    if extended {
        *text = &text[1..];
    }
    if let Some(rest) = text.strip_prefix('W') {
        *text = rest;
        let week = u8::try_from(digits(text, 2)?).ok()?;
        // A hyphen followed by a digit is the weekday delimiter, whether or not
        // a time part follows.
        let day = if extended && text.starts_with('-') {
            let rest = &text[1..];
            if rest.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                *text = rest;
                digits(text, 1)?
            } else {
                1
            }
        } else if extended {
            1
        } else if text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            digits(text, 1)?
        } else {
            1
        };
        let day = Date::from_iso_week_date(year, week, weekday(day)?).ok()?;
        return (1..=9999).contains(&day.year()).then_some(day);
    }
    let month = Month::try_from(u8::try_from(digits(text, 2)?).ok()?).ok()?;
    if extended {
        *text = text.strip_prefix('-')?;
    }
    Date::from_calendar_date(year, month, u8::try_from(digits(text, 2)?).ok()?).ok()
}

// Python accepts basic and extended clocks with optional minutes, seconds and a
// decimal fraction on the seconds. Offsets reuse the grammar.
fn clock(text: &mut &str) -> Option<(u8, u8, u8, u32)> {
    let hour = u8::try_from(digits(text, 2)?).ok()?;
    let mut minute = 0;
    let mut second = 0;
    let colon = text.starts_with(':');
    let mut has_seconds = false;
    if colon || text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        if colon {
            *text = &text[1..];
        }
        minute = u8::try_from(digits(text, 2)?).ok()?;
        if (colon && text.starts_with(':'))
            || (!colon && text.as_bytes().first().is_some_and(u8::is_ascii_digit))
        {
            if colon {
                *text = &text[1..];
            }
            second = u8::try_from(digits(text, 2)?).ok()?;
            has_seconds = true;
        }
    }
    let mut micros = 0;
    if let Some(rest) = text.strip_prefix(['.', ',']) {
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 || !has_seconds {
            return None;
        }
        // Python keeps the first six digits and drops the rest.
        let precision = n.min(6);
        micros = rest[..precision].parse::<u32>().ok()? * 10_u32.pow((6 - precision) as u32);
        *text = &rest[n..];
    }
    Some((hour, minute, second, micros))
}

/// Parse one string the way Python's `datetime.fromisoformat` does.
///
/// Only a trailing `Z` is the UTC marker, matching CPython. Any single
/// character separates the date from the time.
pub(crate) fn parse(input: &str) -> Option<Stamp> {
    let replaced = match input.strip_suffix('Z') {
        Some(rest) => format!("{rest}+00:00"),
        None => input.to_owned(),
    };
    let mut text = replaced.as_str();
    let mut day = date(&mut text)?;
    if text.is_empty() {
        return Some(Stamp {
            local: day.midnight(),
            offset: 0,
            aware: false,
        });
    }
    let mut chars = text.chars();
    chars.next()?;
    text = chars.as_str();
    let (h, m, s, us) = clock(&mut text)?;
    let time = if (h, m, s, us) == (24, 0, 0, 0) {
        day = day.next_day().filter(|d| d.year() <= 9999)?;
        Time::MIDNIGHT
    } else {
        Time::from_hms_micro(h, m, s, us).ok()?
    };
    let mut aware = false;
    let mut offset = 0;
    if let Some(rest) = text.strip_prefix(['+', '-']) {
        let sign = if text.starts_with('-') { -1 } else { 1 };
        text = rest;
        let (h, m, s, us) = clock(&mut text)?;
        let whole = i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(s);
        let parsed = whole * SECOND + i64::from(us);
        // Python rejects an offset of a full day or more.
        if parsed >= DAY {
            return None;
        }
        offset = sign * parsed;
        aware = true;
    }
    text.is_empty().then_some(Stamp {
        local: day.with_time(time),
        offset,
        aware,
    })
}
