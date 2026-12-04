//! Weekly AgentMesh dogfood aggregate and shadow-promotion gate evidence,
//! ported from `agentmesh_weekly_summary.py`.
//!
//! This crate is the deterministic core: the request carries the already-parsed
//! ledger events (the vault wrapper globs the ledger directory and reads the
//! JSONL lines, annotating each event with `_source_file`/`_source_line`) and the
//! pin under evaluation. In return it produces the weekly summary, the
//! `gate_shadow_evidence` block and the rendered Markdown report. Nothing here
//! opens a file, runs a process or calls Multica.
//!
//! Two properties are load-bearing and are the reason the gate can never be
//! closed from demo data: `live_only` drops `run_source=fixture` and
//! `synthetic=true` events before any count is taken, and the gate's
//! `evidence_scope` only counts events whose `toolchain_tag` is the current pin.
//! `qualification_note` is the sentence the owner reads when deciding a
//! cutover, so it is preserved verbatim.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Ledger `event_type` every AgentMesh observation carries.
pub const AGENTMESH_EVENT_TYPE: &str = "agentmesh_shadow_observation";

/// Event kinds that count as a shadow mismatch.
///
/// Python's `MISMATCH_KINDS` frozenset. Membership is the whole contract; order
/// means nothing.
pub const MISMATCH_KINDS: [&str; 2] = [
    "agentmesh_shadow_mismatch",
    "agentmesh_snapshot_identity_mismatch",
];

/// Event kinds that count as a shadow match.
pub const SUCCESS_KINDS: [&str; 1] = ["agentmesh_shadow_match"];

/// Canary fallback event kind, also a non-empty snapshot hint.
pub const CANARY_FALLBACK_KIND: &str = "agentmesh_canary_mismatch_fallback";

/// Event kinds that prove the candidate observed a non-empty snapshot.
///
/// Python's `NON_EMPTY_HINT_KINDS` = `SUCCESS_KINDS | MISMATCH_KINDS |
/// {CANARY_FALLBACK_KIND}`.
pub const NON_EMPTY_HINT_KINDS: [&str; 4] = [
    "agentmesh_shadow_match",
    "agentmesh_shadow_mismatch",
    "agentmesh_snapshot_identity_mismatch",
    CANARY_FALLBACK_KIND,
];

/// Shadow promotion gate thresholds (plan Stage C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateShadow {
    /// Distinct calendar days of evidence.
    pub min_calendar_days: i64,
    /// Live shadow runs on the current pin.
    pub min_live_shadow_runs: i64,
    /// Runs whose candidate observed a non-empty snapshot.
    pub min_non_empty_snapshots: i64,
    /// Mismatches the owner has not adjudicated.
    pub max_unexplained_mismatches: i64,
    /// p95 shadow latency in milliseconds.
    pub max_p95_latency_ms: i64,
}

/// Python's `GATE_SHADOW` dictionary.
pub const GATE_SHADOW: GateShadow = GateShadow {
    min_calendar_days: 7,
    min_live_shadow_runs: 100,
    min_non_empty_snapshots: 20,
    max_unexplained_mismatches: 0,
    max_p95_latency_ms: 2000,
};

impl GateShadow {
    /// The gate thresholds as the summary's `thresholds` object.
    #[must_use]
    pub fn to_json(self) -> Value {
        json!({
            "min_calendar_days": self.min_calendar_days,
            "min_live_shadow_runs": self.min_live_shadow_runs,
            "min_non_empty_snapshots": self.min_non_empty_snapshots,
            "max_unexplained_mismatches": self.max_unexplained_mismatches,
            "max_p95_latency_ms": self.max_p95_latency_ms,
        })
    }
}

/// The gate note the owner reads. Preserved verbatim from the Python module.
pub const QUALIFICATION_NOTE: &str = "Never mark time/evidence gates complete from fixture data alone. live_only filtering excludes run_source=fixture and synthetic=true.";

/// Python's `WEEK_ID_RE` pattern, kept as text for the callers that document it.
pub const WEEK_ID_PATTERN: &str = r"^\d{4}-W\d{2}$";

/// Python's `WEEK_ID_RE.match` on the CLI's `--week` value.
///
/// This is the shape check only. The crate does not validate a `week_id` inside
/// `summarize_events`, because the Python function does not either.
#[must_use]
pub fn is_week_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 8
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5] == b'W'
        && bytes[6..].iter().all(u8::is_ascii_digit)
}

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

/// Python's `parse_ts`: strip, rewrite a trailing `Z`, parse, else `None`.
///
/// The accepted grammar is `datetime.fromisoformat`'s for a timestamp:
///
/// - a calendar date, extended (`YYYY-MM-DD`) or basic (`YYYYMMDD`), or an ISO
///   week date (`YYYY-Www[-D]`, `YYYYWww[D]`);
/// - one separator character of any kind before the time;
/// - a time in `HH`, `HH:MM[:SS[.ffffff]]` (extended) or `HHMM[SS[.ffffff]]`
///   (basic) form, with `.` or `,` before the fraction;
/// - an optional `±HH`, `±HHMM`, `±HH:MM`, `±HHMMSS` or `±HH:MM:SS` offset with
///   the same optional fraction, under 24 hours in absolute value.
///
/// A written hour of 24 rolls the date forward one day and requires a zero
/// minute, second and microsecond. An empty text, an ordinal date (`YYYY-DDD`,
/// which `fromisoformat` also rejects) and any other shape are `None`, which is
/// the caller's "no timestamp".
#[must_use]
pub fn parse_ts(text: &str) -> Option<Timestamp> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Python rewrites a trailing `Z` before parsing, so `2026-12-01Z` reaches
    // the parser as `2026-12-01+00:00`: a separator plus a zero time.
    let rewritten;
    let text = match text.strip_suffix('Z') {
        Some(head) => {
            rewritten = format!("{head}+00:00");
            rewritten.as_str()
        }
        None => text,
    };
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
// Python float and value spelling
// ---------------------------------------------------------------------------

/// Python's `repr` for a float: shortest round-trip digits, fixed notation while
/// the decimal exponent is in `[-4, 16)`, scientific otherwise.
#[must_use]
pub fn py_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let negative = value.is_sign_negative();
    let magnitude = value.abs();
    let mut body = if magnitude == 0.0 {
        "0.0".to_owned()
    } else {
        let scientific = format!("{magnitude:e}");
        let (mantissa, exponent) = scientific
            .split_once('e')
            .unwrap_or((scientific.as_str(), "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let digits: String = mantissa
            .chars()
            .filter(|character| *character != '.')
            .collect();
        if (-4..16).contains(&exponent) {
            if exponent >= 0 {
                let integer_digits = usize::try_from(exponent + 1).unwrap_or(1);
                if digits.len() <= integer_digits {
                    format!("{digits}{}.0", "0".repeat(integer_digits - digits.len()))
                } else {
                    format!(
                        "{}.{}",
                        &digits[..integer_digits],
                        &digits[integer_digits..]
                    )
                }
            } else {
                let zeros = usize::try_from(-exponent - 1).unwrap_or(0);
                format!("0.{}{digits}", "0".repeat(zeros))
            }
        } else if digits.len() > 1 {
            format!(
                "{}.{}e{}{:02}",
                &digits[..1],
                &digits[1..],
                if exponent < 0 { '-' } else { '+' },
                exponent.unsigned_abs()
            )
        } else {
            format!(
                "{digits}e{}{:02}",
                if exponent < 0 { '-' } else { '+' },
                exponent.unsigned_abs()
            )
        }
    };
    if negative {
        body.insert(0, '-');
    }
    body
}

fn py_number(number: &serde_json::Number) -> String {
    if number.is_f64() {
        py_float_repr(number.as_f64().unwrap_or(f64::NAN))
    } else {
        number.to_string()
    }
}

/// Python's `str` for a JSON value: a string stays unquoted, everything else is
/// `repr`.
#[must_use]
pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python's `repr` for a JSON value.
///
/// Objects are rendered in the crate's sorted key order; Python follows
/// insertion order, so a multi-key object is the one place the two spellings can
/// differ. Ledger values that reach a rendered field are scalars.
#[must_use]
pub fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => py_number(number),
        Value::String(text) => quote(text),
        Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", rendered.join(", "))
        }
        Value::Object(map) => {
            let rendered: Vec<String> = map
                .iter()
                .map(|(key, value)| format!("{}: {}", quote(key), py_repr(value)))
                .collect();
            format!("{{{}}}", rendered.join(", "))
        }
    }
}

fn quote(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{}\"", escape_into(text, '"'))
    } else {
        format!("'{}'", escape_into(text, '\''))
    }
}

fn escape_into(text: &str, quote: char) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ if character == quote => {
                escaped.push('\\');
                escaped.push(character);
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

/// Python truthiness of a JSON value; a missing value is `None`.
#[must_use]
pub fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn py_or_text(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(found) if py_truthy(Some(found)) => py_str(found),
        _ => fallback.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Weekly aggregate
// ---------------------------------------------------------------------------

/// Python's `_percentile`: rank interpolation over a sorted sample.
///
/// The single-sample short-circuit is what keeps one observation's p95 equal to
/// that observation rather than an interpolation.
#[must_use]
pub fn percentile(sorted_values: &[f64], pct: f64) -> Option<f64> {
    let last = sorted_values.len().checked_sub(1)?;
    if last == 0 {
        return Some(sorted_values[0]);
    }
    let rank = last as f64 * pct;
    let low = rank.floor();
    let high = rank.ceil();
    let low_index = index_of(low, last)?;
    if low == high {
        return Some(sorted_values[low_index]);
    }
    let high_index = index_of(high, last)?;
    let weight = rank - low;
    Some(sorted_values[low_index] * (1.0 - weight) + sorted_values[high_index] * weight)
}

fn index_of(rank: f64, last: usize) -> Option<usize> {
    if rank < 0.0 {
        return None;
    }
    let index = rank as usize;
    (index <= last).then_some(index)
}

/// Python's `iso_week_id`.
#[must_use]
pub fn iso_week_id(day: Date) -> String {
    day.iso_week_id()
}

/// Python's `default_week_id(today)`. The crate has no clock, so the caller
/// supplies today.
#[must_use]
pub fn default_week_id(today: Date) -> String {
    iso_week_id(today)
}

/// Python's `filter_week`: keep the events whose `ts` falls in `week_id`.
#[must_use]
pub fn filter_week<'a>(events: &'a [Value], week_id: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| week_matches(event, week_id))
        .collect()
}

fn week_matches(event: &Value, week_id: &str) -> bool {
    let text = py_or_text(event.get("ts"), "");
    parse_ts(&text).is_some_and(|stamp| stamp.date.iso_week_id() == week_id)
}

/// The `summarize_events` arguments, mirroring the Python keyword arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummarizeOptions {
    /// ISO week to scope to. `None` applies no filter.
    pub week_id: Option<String>,
    /// Authority mode echoed into the summary.
    pub authority_mode: String,
    /// Pin under evaluation; only its events count as gate evidence.
    pub current_tag: String,
    /// Previous pin echoed into the summary. Empty renders and emits as null.
    pub previous_tag: String,
    /// Drop fixture and synthetic events. Python defaults to `true`.
    pub live_only: bool,
}

/// Python's `summarize_events`.
///
/// Fixture and synthetic events are dropped when `live_only`, so a fixture-only
/// ledger reports `run_count: 0` and a gate that is not qualified.
pub fn summarize_events(events: &[Value], options: &SummarizeOptions) -> Result<Value, OpsError> {
    if let Some(invalid) = events.iter().position(|event| !event.is_object()) {
        return Err(OpsError::invalid_request(format!(
            "events[{invalid}] must be a JSON object"
        )));
    }

    // Python's `if week_id:` — an empty string from the caller applies no week
    // filter, exactly as `None` does.
    let week_scoped: Vec<&Value> = match options.week_id.as_deref() {
        Some(week_id) if !week_id.is_empty() => filter_week(events, week_id),
        _ => events.iter().collect(),
    };
    let scoped: Vec<&Value> = if options.live_only {
        week_scoped
            .into_iter()
            .filter(|event| is_live(event))
            .collect()
    } else {
        week_scoped
    };

    let mut kind_counts: BTreeMap<String, i64> = BTreeMap::new();
    for event in &scoped {
        let kind = py_or_text(event.get("event_kind"), "unknown");
        *kind_counts.entry(kind).or_insert(0) += 1;
    }
    let mut failure_counts: BTreeMap<String, i64> = BTreeMap::new();
    for event in &scoped {
        if let Some(code) = event
            .get("failure_code")
            .filter(|value| py_truthy(Some(*value)))
        {
            *failure_counts.entry(py_str(code)).or_insert(0) += 1;
        }
    }
    let latencies = sorted_latencies(&scoped);
    let days = active_days(&scoped);

    let match_count: i64 = SUCCESS_KINDS
        .iter()
        .filter_map(|kind| kind_counts.get(*kind))
        .sum();
    let mismatch_count: i64 = MISMATCH_KINDS
        .iter()
        .filter_map(|kind| kind_counts.get(*kind))
        .sum();
    let run_count = scoped.len() as i64;

    // Gate evidence belongs to the candidate artifact under evaluation.
    // Historical failures from a previous immutable pin stay visible in the
    // weekly metrics but must not poison the current pin's acceptance window.
    let gate_scoped: Vec<&Value> = scoped
        .iter()
        .copied()
        .filter(|event| py_or_text(event.get("toolchain_tag"), "") == options.current_tag)
        .collect();
    let mut gate_kind_counts: BTreeMap<String, i64> = BTreeMap::new();
    for event in &gate_scoped {
        let kind = py_or_text(event.get("event_kind"), "unknown");
        *gate_kind_counts.entry(kind).or_insert(0) += 1;
    }
    let gate_latencies = sorted_latencies(&gate_scoped);
    let gate_days = active_days(&gate_scoped);
    let gate_mismatch_count: i64 = MISMATCH_KINDS
        .iter()
        .filter_map(|kind| gate_kind_counts.get(*kind))
        .sum();
    let gate_non_empty: i64 = NON_EMPTY_HINT_KINDS
        .iter()
        .filter_map(|kind| gate_kind_counts.get(*kind))
        .sum();
    // Explicit same-pin adjudication remains future work.
    let unexplained = gate_mismatch_count;

    let calendar_days = gate_days.len() as i64;
    let p50 = percentile(&latencies, 0.50);
    let p95 = percentile(&latencies, 0.95);
    let gate_p95 = percentile(&gate_latencies, 0.95);
    let success_rate = (run_count != 0).then(|| match_count as f64 / run_count as f64);
    let parity_rate = (match_count + mismatch_count != 0)
        .then(|| match_count as f64 / (match_count + mismatch_count) as f64);

    let live_runs = gate_scoped.len() as i64;
    let check_calendar_days = calendar_days >= GATE_SHADOW.min_calendar_days;
    let check_live_shadow_runs = live_runs >= GATE_SHADOW.min_live_shadow_runs;
    let check_non_empty_snapshots = gate_non_empty >= GATE_SHADOW.min_non_empty_snapshots;
    let check_unexplained_mismatches = unexplained <= GATE_SHADOW.max_unexplained_mismatches;
    let check_p95_latency_ms =
        live_runs != 0 && gate_p95.is_some_and(|p95| p95 <= GATE_SHADOW.max_p95_latency_ms as f64);
    let qualified = check_calendar_days
        && check_live_shadow_runs
        && check_non_empty_snapshots
        && check_unexplained_mismatches
        && check_p95_latency_ms
        && live_runs != 0;
    let checks = json!({
        "calendar_days": check_calendar_days,
        "live_shadow_runs": check_live_shadow_runs,
        "non_empty_snapshots": check_non_empty_snapshots,
        "unexplained_mismatches": check_unexplained_mismatches,
        "p95_latency_ms": check_p95_latency_ms,
    });

    Ok(json!({
        "schema_version": "agentmesh-dogfood-weekly.v0",
        "week_id": options.week_id,
        "authority_mode": options.authority_mode,
        "current_tag": options.current_tag,
        "previous_tag": (!options.previous_tag.is_empty()).then(|| options.previous_tag.clone()),
        "live_only": options.live_only,
        "run_count": run_count,
        "match_count": match_count,
        "mismatch_count": mismatch_count,
        "success_rate": success_rate,
        "parity_rate": parity_rate,
        "event_kind_counts": counts_to_json(&kind_counts),
        "failure_code_counts": counts_to_json(&failure_counts),
        "latency_ms": { "p50": p50, "p95": p95, "samples": latencies.len() as i64 },
        "active_days": days,
        "gate_shadow_evidence": {
            "gate_id": "shadow_promotion_G3_evidence",
            "evidence_scope": {
                "kind": "current_pin",
                "toolchain_tag": options.current_tag,
                "event_count": live_runs,
                "active_days": gate_days,
            },
            "thresholds": GATE_SHADOW.to_json(),
            "observed": {
                "calendar_days": calendar_days,
                "live_shadow_runs": live_runs,
                "non_empty_snapshots": gate_non_empty,
                "unexplained_mismatches": unexplained,
                "p95_latency_ms": gate_p95,
            },
            "checks": checks,
            "qualified": qualified,
            "qualification_note": QUALIFICATION_NOTE,
        },
        "canary_gate": {
            "gate_id": "canary_G4_evidence",
            "status": "not_started",
            "note": "Wave 5+; requires live Multica mutation approvals",
        },
    }))
}

fn is_live(event: &Value) -> bool {
    py_or_text(event.get("run_source"), "") != "fixture" && !py_truthy(event.get("synthetic"))
}

fn latency_of(event: &Value) -> Option<f64> {
    match event.get("shadow_latency_ms")? {
        Value::Number(number) => number.as_f64(),
        // Python's `isinstance(True, int)` is true, so a bool is a sample.
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn sorted_latencies(events: &[&Value]) -> Vec<f64> {
    let mut values: Vec<f64> = events
        .iter()
        .filter_map(|event| latency_of(event))
        .collect();
    values.sort_by(|left, right| left.partial_cmp(right).unwrap_or(Ordering::Equal));
    values
}

fn active_days(events: &[&Value]) -> Vec<String> {
    let mut days = BTreeSet::new();
    for event in events {
        let text = py_or_text(event.get("ts"), "");
        if let Some(stamp) = parse_ts(&text) {
            days.insert(stamp.date.isoformat());
        }
    }
    days.into_iter().collect()
}

fn counts_to_json(counts: &BTreeMap<String, i64>) -> Value {
    let mut map = Map::new();
    for (key, value) in counts {
        map.insert(key.clone(), json!(value));
    }
    Value::Object(map)
}

// ---------------------------------------------------------------------------
// Markdown renderer
// ---------------------------------------------------------------------------

/// Python's `render_weekly_markdown`: an exact string, one line per branch.
#[must_use]
pub fn render_weekly_markdown(summary: &Value) -> String {
    let root = summary.as_object();
    let gate = as_object(summary.get("gate_shadow_evidence"));
    let scope = as_object(lookup(gate, "evidence_scope"));
    let observed = as_object(lookup(gate, "observed"));
    let checks = as_object(lookup(gate, "checks"));
    let thresholds = as_object(lookup(gate, "thresholds"));
    let latency = as_object(summary.get("latency_ms"));
    let canary = as_object(summary.get("canary_gate"));

    let mut lines: Vec<String> = vec![
        format!(
            "# AgentMesh dogfood weekly — {}",
            text(lookup(root, "week_id"))
        ),
        String::new(),
        "Secret-free summary generated from feedback-events AgentMesh observations.".to_owned(),
        String::new(),
        "## Pin / authority".to_owned(),
        String::new(),
        format!(
            "- authority_mode: `{}`",
            text(lookup(root, "authority_mode"))
        ),
        format!("- current_tag: `{}`", text(lookup(root, "current_tag"))),
        format!(
            "- previous_tag: `{}`",
            py_or_text(lookup(root, "previous_tag"), "(none)")
        ),
        format!("- live_only: `{}`", text(lookup(root, "live_only"))),
        String::new(),
        "## Run metrics".to_owned(),
        String::new(),
        format!("- run_count: **{}**", text(lookup(root, "run_count"))),
        format!("- match_count: {}", text(lookup(root, "match_count"))),
        format!("- mismatch_count: {}", text(lookup(root, "mismatch_count"))),
        format!("- success_rate: {}", text(lookup(root, "success_rate"))),
        format!("- parity_rate: {}", text(lookup(root, "parity_rate"))),
        format!(
            "- latency p50/p95 ms: {} / {}",
            text(lookup(latency, "p50")),
            text(lookup(latency, "p95"))
        ),
        String::new(),
        "### Event kinds".to_owned(),
        String::new(),
    ];
    if let Some(kinds) = as_object(summary.get("event_kind_counts")) {
        for (kind, count) in kinds {
            lines.push(format!("- `{kind}`: {}", text(Some(count))));
        }
    }
    if !py_truthy(summary.get("event_kind_counts")) {
        lines.push("- (none)".to_owned());
    }
    lines.extend([String::new(), "### Failure codes".to_owned(), String::new()]);
    if let Some(codes) = as_object(summary.get("failure_code_counts")) {
        for (code, count) in codes {
            lines.push(format!("- `{code}`: {}", text(Some(count))));
        }
    }
    if !py_truthy(summary.get("failure_code_counts")) {
        lines.push("- (none)".to_owned());
    }
    lines.extend([
        String::new(),
        "## Shadow evidence gate (G3 prerequisites)".to_owned(),
        String::new(),
        format!("- qualified: **{}**", text(lookup(gate, "qualified"))),
        format!(
            "- evidence_scope: `{}` / `{}` ({} events)",
            text(lookup(scope, "kind")),
            text(lookup(scope, "toolchain_tag")),
            text(lookup(scope, "event_count"))
        ),
        format!("- note: {}", text(lookup(gate, "qualification_note"))),
        String::new(),
        "| Check | Observed | Threshold | Pass |".to_owned(),
        "|---|---:|---:|---|".to_owned(),
        format!(
            "| calendar_days | {} | >= {} | {} |",
            text(lookup(observed, "calendar_days")),
            text(lookup(thresholds, "min_calendar_days")),
            text(lookup(checks, "calendar_days"))
        ),
        format!(
            "| live_shadow_runs | {} | >= {} | {} |",
            text(lookup(observed, "live_shadow_runs")),
            text(lookup(thresholds, "min_live_shadow_runs")),
            text(lookup(checks, "live_shadow_runs"))
        ),
        format!(
            "| non_empty_snapshots | {} | >= {} | {} |",
            text(lookup(observed, "non_empty_snapshots")),
            text(lookup(thresholds, "min_non_empty_snapshots")),
            text(lookup(checks, "non_empty_snapshots"))
        ),
        format!(
            "| unexplained_mismatches | {} | <= {} | {} |",
            text(lookup(observed, "unexplained_mismatches")),
            text(lookup(thresholds, "max_unexplained_mismatches")),
            text(lookup(checks, "unexplained_mismatches"))
        ),
        format!(
            "| p95_latency_ms | {} | <= {} | {} |",
            text(lookup(observed, "p95_latency_ms")),
            text(lookup(thresholds, "max_p95_latency_ms")),
            text(lookup(checks, "p95_latency_ms"))
        ),
        String::new(),
        "## Canary / cutover".to_owned(),
        String::new(),
        format!(
            "- {}: {}",
            text(lookup(canary, "status")),
            text(lookup(canary, "note"))
        ),
        String::new(),
    ]);
    lines.join("\n")
}

fn as_object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn lookup<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    object.and_then(|map| map.get(key))
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(found) => py_str(found),
        None => "None".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Request handling
// ---------------------------------------------------------------------------

/// Handle one request document.
///
/// | `op` | Additional request fields | Result |
/// | --- | --- | --- |
/// | `iso_week_id` | `day` (`YYYY-MM-DD`) | the ISO week id string |
/// | `summarize_events` | `events`, `week_id`, `authority_mode`, `current_tag`, `previous_tag`, `live_only` | the summary document |
/// | `render_weekly_markdown` | `summary` (object) | the rendered Markdown string |
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("request.op must be a string"))?;
    match op {
        "iso_week_id" => {
            let day = required_text(object, "day")?;
            let date = Date::from_iso(day).ok_or_else(|| {
                OpsError::invalid_request(format!("day is not an ISO date: {day}"))
            })?;
            Ok(Value::String(iso_week_id(date)))
        }
        "summarize_events" => summarize_request(object),
        "render_weekly_markdown" => {
            let summary = object
                .get("summary")
                .filter(|value| value.is_object())
                .ok_or_else(|| OpsError::invalid_request("summary must be a JSON object"))?;
            Ok(Value::String(render_weekly_markdown(summary)))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn summarize_request(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let events = object
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("events must be an array"))?;
    let week_id = match object.get("week_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(OpsError::invalid_request(
                "week_id must be a string or null",
            ))
        }
    };
    let authority_mode = required_text(object, "authority_mode")?.to_owned();
    let current_tag = required_text(object, "current_tag")?.to_owned();
    let previous_tag = match object.get("previous_tag") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            return Err(OpsError::invalid_request(
                "previous_tag must be a string or null",
            ))
        }
    };
    let live_only = match object.get("live_only") {
        None => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err(OpsError::invalid_request("live_only must be a boolean")),
    };
    let options = SummarizeOptions {
        week_id,
        authority_mode,
        current_tag,
        previous_tag,
        live_only,
    };
    summarize_events(events, &options)
}

fn required_text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> Date {
        Date::from_iso(text).expect("valid date")
    }

    #[test]
    fn iso_week_id_matches_python() {
        assert_eq!(iso_week_id(date("2026-01-01")), "2026-W01");
        assert_eq!(iso_week_id(date("2026-11-30")), "2026-W49");
        assert_eq!(iso_week_id(date("2026-12-31")), "2026-W53");
        assert_eq!(iso_week_id(date("2027-01-01")), "2026-W53");
        assert_eq!(iso_week_id(date("2027-01-04")), "2027-W01");
        assert_eq!(iso_week_id(date("2024-12-30")), "2025-W01");
        assert_eq!(iso_week_id(date("2023-01-01")), "2022-W52");
        assert_eq!(default_week_id(date("2026-12-04")), "2026-W49");
    }

    #[test]
    fn date_rejects_impossible_calendar_days() {
        assert!(Date::new(2026, 2, 29).is_none());
        assert!(Date::new(2024, 2, 29).is_some());
        assert!(Date::new(2026, 13, 1).is_none());
        assert!(Date::new(2026, 0, 1).is_none());
        assert!(Date::new(2026, 4, 31).is_none());
        assert!(Date::from_iso("2026-2-04").is_none());
        assert!(Date::from_iso("2026-02-30").is_none());
        assert!(Date::from_iso("not-a-date").is_none());
    }

    #[test]
    fn parse_ts_accepts_the_forms_a_ledger_writes() {
        let stamp = parse_ts("2026-11-30T09:00:00+00:00").expect("offset form");
        assert_eq!(stamp.date.isoformat(), "2026-11-30");
        assert_eq!((stamp.hour, stamp.minute, stamp.second), (9, 0, 0));
        assert_eq!(stamp.offset_microseconds, Some(0));

        let stamp = parse_ts("2026-11-30T09:00:00Z").expect("Z form");
        assert_eq!(stamp.offset_microseconds, Some(0));

        let stamp = parse_ts(" 2026-11-30 09:00:00.123456-05:30 ").expect("space form");
        assert_eq!(stamp.date.isoformat(), "2026-11-30");
        assert_eq!(stamp.microsecond, 123_456);
        assert_eq!(
            stamp.offset_microseconds,
            Some(-(5 * 3_600_000_000 + 30 * 60_000_000))
        );

        let stamp = parse_ts("2026-11-30").expect("date only");
        assert_eq!(
            (stamp.hour, stamp.minute, stamp.offset_microseconds),
            (0, 0, None)
        );

        let stamp = parse_ts("2026-11-30T09:00+0530").expect("compact offset");
        assert_eq!(
            stamp.offset_microseconds,
            Some(5 * 3_600_000_000 + 30 * 60_000_000)
        );
    }

    /// The forms `datetime.fromisoformat` takes beyond the extended ones a
    /// ledger writes. Every expectation is Python's own output for that text.
    #[test]
    fn parse_ts_takes_every_form_python_takes() {
        assert_eq!(parse_ts("2026-12-01X09:00:00").map(|s| s.hour), Some(9));
        assert_eq!(
            parse_ts("2026-12-01T09:00:00,5").map(|s| s.microsecond),
            Some(500_000)
        );
        assert_eq!(
            parse_ts("2026-12-01T09:00:00+05:30:00").and_then(|s| s.offset_microseconds),
            Some(19_800_000_000)
        );
        assert_eq!(
            parse_ts("2026-12-01T09:00:00+05:30:00.5").and_then(|s| s.offset_microseconds),
            Some(19_800_500_000)
        );
        assert_eq!(parse_ts("2026-12-01T0900").map(|s| s.minute), Some(0));
        assert_eq!(parse_ts("2026-12-01T09").map(|s| s.hour), Some(9));
        assert_eq!(parse_ts("2026-12-01T090000").map(|s| s.second), Some(0));

        // A written hour of 24 rolls the date forward, as Python does.
        let rolled = parse_ts("2026-12-01T24:00:00").expect("24:00");
        assert_eq!(rolled.date.isoformat(), "2026-12-02");
        assert_eq!(rolled.hour, 0);
        assert_eq!(
            parse_ts("2026-12-31T24:00:00").map(|s| s.date.isoformat()),
            Some("2027-01-01".to_owned())
        );

        // Basic dates and week dates, which `date.fromisoformat` also takes.
        assert_eq!(
            parse_ts("20261201T090000").map(|s| s.date.isoformat()),
            Some("2026-12-01".to_owned())
        );
        assert_eq!(
            parse_ts("2026-W49-1T09:00:00").map(|s| s.date.isoformat()),
            Some("2026-11-30".to_owned())
        );
        assert_eq!(
            parse_ts("2026-W53-7").map(|s| s.date.isoformat()),
            Some("2027-01-03".to_owned())
        );
        assert_eq!(
            parse_ts("2026W49").map(|s| s.date.isoformat()),
            Some("2026-11-30".to_owned())
        );
        assert_eq!(
            parse_ts("2026-12-01T09:00:00.1234567").map(|s| s.microsecond),
            Some(123_456)
        );
        // Python keeps seven fractional digits of an offset and drops the rest.
        assert_eq!(
            parse_ts("2026-12-01T09:00:00+05:30:00.1234567").and_then(|s| s.offset_microseconds),
            Some(19_800_123_456)
        );
    }

    #[test]
    fn parse_ts_falls_back_to_none_like_python() {
        assert!(parse_ts("").is_none());
        assert!(parse_ts("   ").is_none());
        assert!(parse_ts("not-a-timestamp").is_none());
        assert!(parse_ts("2026-02-30T00:00:00+00:00").is_none());
        assert!(parse_ts("2026-11-30T09:00:00+99:00").is_none());
        assert!(parse_ts("2026-001").is_none());
        assert!(parse_ts("2026-12-01T24:00:01").is_none());
        assert!(parse_ts("2026-12-01T09:00:00+05:30.5").is_none());
        assert!(parse_ts("2026-12-01TT09:00:00").is_none());
        assert!(parse_ts("2026-12-01T09:00.5").is_none());
        assert!(parse_ts("2026-12-01T09:00:00.").is_none());
        assert!(parse_ts("2026-12-01T09:0000").is_none());
        assert!(parse_ts("2026-12-01T0900:00").is_none());
        assert!(parse_ts("2026-W54-1").is_none());
        assert!(parse_ts("2026-12-01T09:60:00").is_none());
        assert!(parse_ts("2026-12-01T09:00:00+05:3").is_none());
        assert!(parse_ts("2026-12-1").is_none());
        assert!(parse_ts("20261201090000").is_none());
    }

    #[test]
    fn percentile_short_circuits_one_sample_and_interpolates() {
        assert_eq!(percentile(&[], 0.95), None);
        assert_eq!(percentile(&[7.0], 0.5), Some(7.0));
        assert_eq!(percentile(&[7.0], 0.95), Some(7.0));
        assert_eq!(percentile(&[10.0, 20.0], 0.5), Some(15.0));
        assert_eq!(percentile(&[10.0, 20.0], 0.95), Some(19.5));
        assert_eq!(percentile(&[1.0, 2.0, 3.0], 0.5), Some(2.0));
        assert_eq!(percentile(&[1.0, 2.0, 3.0], 0.95), Some(2.9));
    }

    #[test]
    fn float_repr_matches_python() {
        assert_eq!(py_float_repr(5.0), "5.0");
        assert_eq!(py_float_repr(0.5), "0.5");
        assert_eq!(py_float_repr(15.0), "15.0");
        assert_eq!(py_float_repr(19.5), "19.5");
        assert_eq!(py_float_repr(1e-5), "1e-05");
        assert_eq!(py_float_repr(1e16), "1e+16");
        assert_eq!(py_float_repr(-0.0), "-0.0");
        assert_eq!(py_float_repr(1.0 / 3.0), "0.3333333333333333");
    }

    #[test]
    fn python_value_spelling() {
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(5)), "5");
        assert_eq!(py_str(&json!(5.0)), "5.0");
        assert_eq!(py_str(&json!("text")), "text");
        assert_eq!(py_repr(&json!(["a", 1])), "['a', 1]");
        assert_eq!(py_repr(&json!({"k": "it's"})), "{'k': \"it's\"}");
        assert!(!py_truthy(Some(&json!(0))));
        assert!(!py_truthy(Some(&json!(""))));
        assert!(py_truthy(Some(&json!(0.5))));
        assert!(py_truthy(Some(&json!([0]))));
    }

    #[test]
    fn week_id_shape_matches_the_python_regex() {
        assert!(is_week_id("2026-W49"));
        assert!(!is_week_id("2026-W4"));
        assert!(!is_week_id("2026-49"));
        assert!(!is_week_id("26-W49"));
        assert!(!is_week_id("2026-w49"));
        assert!(!is_week_id(""));
    }

    #[test]
    fn empty_string_week_id_applies_no_filter_like_python() {
        let events = json!([
            {"ts": "2026-11-30T09:00:00+00:00", "event_kind": "agentmesh_shadow_match"},
            {"ts": "2026-12-07T09:00:00+00:00", "event_kind": "agentmesh_shadow_match"},
        ]);
        let options = SummarizeOptions {
            week_id: Some(String::new()),
            authority_mode: "python".to_owned(),
            current_tag: "v0.2.0-dev.1".to_owned(),
            previous_tag: String::new(),
            live_only: true,
        };
        let summary = summarize_events(events.as_array().unwrap(), &options).expect("summary");
        assert_eq!(summary["week_id"], json!(""));
        assert_eq!(summary["run_count"], json!(2));
        assert_eq!(summary["active_days"], json!(["2026-11-30", "2026-12-07"]));
    }

    #[test]
    fn request_round_trip_rejects_a_bad_request() {
        assert!(handle(json!(["not", "an", "object"])).is_err());
        assert!(handle(json!({"op": 5})).is_err());
        assert!(handle(json!({"op": "nope"})).is_err());
        assert!(handle(json!({"op": "iso_week_id", "day": "2026-13-01"})).is_err());
        assert!(handle(json!({"op": "summarize_events"})).is_err());
        assert!(handle(json!({"op": "render_weekly_markdown", "summary": []})).is_err());
        assert!(handle(json!({
            "op": "summarize_events",
            "events": [7],
            "authority_mode": "python",
            "current_tag": "v",
        }))
        .is_err());
    }
}
