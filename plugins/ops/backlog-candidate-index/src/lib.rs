//! Machine-local Backlog Promoter candidate index, ported from
//! `backlog_candidate_index.py`.
//!
//! The Python module is the cache contract two live scripts depend on:
//! `select-backlog-promotions.py` writes and reads the index, and
//! `apply-backlog-promotions.py` repairs it after an authoritative apply. This
//! crate ports that contract and nothing else. It never opens a file, never
//! calls `tempfile`, never reads an environment variable and never looks at
//! `Path.home()`: the request supplies `now`, the TTL, the cache JSON text and
//! the promoted/age-boosted id sets, and the caller keeps the write.
//!
//! Keeping the write out of the crate is deliberate. `save_candidate_index` and
//! `update_candidate_index_after_apply` return the document the caller would
//! write, so the vault wrapper still decides whether a cache may be created or
//! replaced. That is also why the Python `path.exists()` guard is an input flag
//! here ([`save_candidate_index`]'s caller always writes; the update pass takes
//! `cache_exists`): "never create a missing cache" has to stay a property of
//! the request, not of a filesystem this crate cannot see.
//!
//! See `docs/python-migration-v0.md` for the port conventions and
//! `testdata/README.md` for the Python command behind every expected file.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Python's `DEFAULT_INDEX_TTL_MINUTES`.
pub const DEFAULT_INDEX_TTL_MINUTES: i64 = 120;

/// Python's `INDEX_STATUSES` frozenset, in the order this crate reports it.
///
/// A refresh is complete only when it scanned every value here.
pub const INDEX_STATUSES: [&str; 2] = ["backlog", "blocked"];

/// Python's `ISSUE_FIELDS`, in the exact order `compact_issue` keeps them.
pub const ISSUE_FIELDS: [&str; 12] = [
    "id",
    "identifier",
    "status",
    "title",
    "description",
    "priority",
    "project_id",
    "assignee_id",
    "assignee_type",
    "created_at",
    "updated_at",
    "metadata",
];

/// The `schema_version` the index document must carry to be readable.
pub const SCHEMA_VERSION: i64 = 1;

/// The candidate state for an issue the owner reserved for a human.
pub const STATE_HUMAN_OWNED: &str = "human_owned";
/// The candidate state for an issue that must be split before promotion.
pub const STATE_SPLIT_REQUIRED: &str = "split_required";
/// The candidate state for an issue that is blocked or waiting on something.
pub const STATE_BLOCKED: &str = "blocked";
/// The candidate state for an issue the age boost already raised.
pub const STATE_AGE_BOOSTED: &str = "age_boosted";
/// The candidate state for an issue nothing else claims.
pub const STATE_READY: &str = "ready";
/// The bucket a cached row without a state falls into when counts recompute.
pub const STATE_UNKNOWN: &str = "unknown";

/// Cache status: the caller's flag says the cache does not exist.
pub const LOAD_MISS: &str = "miss";
/// Cache status: the cache text is not a readable index document.
pub const LOAD_INVALID: &str = "invalid";
/// Cache status: the cache is older than the TTL allows.
pub const LOAD_STALE: &str = "stale";
/// Cache status: the cache is readable and fresh.
pub const LOAD_HIT: &str = "hit";

/// The `work_owner` metadata value that reserves an issue for a human.
const WORK_OWNER_HUMAN: &str = "human";

// ---------------------------------------------------------------------------
// Python value semantics
// ---------------------------------------------------------------------------

/// Python truthiness for a JSON value.
///
/// `None`, `False`, zero, `""`, `[]` and `{}` are false; everything else is
/// true. The Python module leans on this in `candidate_index_refresh_is_complete`
/// (`not early_stop_reason`), in `candidate_state` (`md.get("waiting_on")`) and
/// in `str(row.get("id") or "")`.
#[must_use]
pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().is_some_and(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(entries) => !entries.is_empty(),
    }
}

/// Python's `str()` for the values an index can carry.
///
/// Scalars match Python exactly. Arrays and objects fall back to compact JSON
/// where Python falls back to `repr`, which only matters for text that could
/// carry a blocked marker.
#[must_use]
pub fn py_text(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

/// Python's `str(value or "")`.
fn py_text_or_empty(value: Option<&Value>) -> String {
    value
        .filter(|value| is_truthy(value))
        .map_or_else(String::new, py_text)
}

/// A request field, treating JSON `null` as Python's `None` absence.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

// ---------------------------------------------------------------------------
// Blocked marker matcher
// ---------------------------------------------------------------------------

/// Python's `\s` for a `str` pattern.
///
/// That is the Unicode `White_Space` property plus the four ASCII separator
/// characters `\x1c`-`\x1f`, which `re` accepts but `char::is_whitespace` does
/// not.
fn is_pattern_space(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

/// The Python pattern `(?:^|\n)\s*(?:blocked|waiting on)\s*[:：]`, as a search.
///
/// `^` is the start of the text (the pattern carries no `MULTILINE`) and `\n`
/// is the only line break the pattern names, so the candidate start positions
/// are index 0 and every newline. The colon alternatives are the ASCII colon
/// and the full-width colon `U+FF1A`.
fn contains_blocked_marker(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let starts = std::iter::once(0).chain(
        characters
            .iter()
            .enumerate()
            .filter(|(_, character)| **character == '\n')
            .map(|(index, _)| index),
    );
    starts
        .into_iter()
        .any(|start| marker_starts_at(&characters, start))
}

/// Whether the blocked/waiting-on marker starts at the given index.
fn marker_starts_at(characters: &[char], start: usize) -> bool {
    let mut index = skip_pattern_space(characters, start);
    let keyword_length = if starts_with_at(characters, index, "blocked") {
        "blocked".len()
    } else if starts_with_at(characters, index, "waiting on") {
        "waiting on".len()
    } else {
        return false;
    };
    index += keyword_length;
    index = skip_pattern_space(characters, index);
    characters
        .get(index)
        .is_some_and(|character| *character == ':' || *character == '\u{ff1a}')
}

/// Index of the first non-space character at or after `start`.
fn skip_pattern_space(characters: &[char], start: usize) -> usize {
    let mut index = start;
    while characters
        .get(index)
        .is_some_and(|character| is_pattern_space(*character))
    {
        index += 1;
    }
    index
}

/// Whether `needle` occurs in `characters` at `index`.
fn starts_with_at(characters: &[char], index: usize, needle: &str) -> bool {
    let Some(rest) = characters.get(index..) else {
        return false;
    };
    let mut actual = rest.iter();
    let mut expected = needle.chars();
    loop {
        match (expected.next(), actual.next()) {
            (None, _) => return true,
            (Some(want), Some(have)) if want == *have => {}
            _ => return false,
        }
    }
}

// ---------------------------------------------------------------------------
// ISO-8601 datetimes
// ---------------------------------------------------------------------------

/// A `datetime.datetime` as Python's `fromisoformat` builds it.
///
/// The components are the *wall clock* the text spelled, so [`Self::isoformat`]
/// reproduces Python's `datetime.isoformat()` and keeps the original UTC
/// offset, while [`Self::utc_microseconds`] is what the age arithmetic needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    /// Calendar year, 1-9999.
    pub year: i32,
    /// Month, 1-12.
    pub month: u32,
    /// Day of month, 1-31.
    pub day: u32,
    /// Hour, 0-23.
    pub hour: u32,
    /// Minute, 0-59.
    pub minute: u32,
    /// Second, 0-59.
    pub second: u32,
    /// Microsecond, 0-999999.
    pub microsecond: u32,
    /// Seconds east of UTC, or `None` for Python's naive datetime.
    pub offset_seconds: Option<i32>,
}

impl DateTime {
    /// Whether Python would call this datetime aware.
    #[must_use]
    pub const fn is_aware(self) -> bool {
        self.offset_seconds.is_some()
    }

    /// Microseconds since the Unix epoch, in UTC.
    #[must_use]
    pub fn utc_microseconds(self) -> i128 {
        let days = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        let seconds = days * 86_400
            + i64::from(self.hour) * 3_600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
            - i64::from(self.offset_seconds.unwrap_or(0));
        i128::from(seconds) * 1_000_000 + i128::from(self.microsecond)
    }

    /// Python's `datetime.isoformat()`, including the `+HH:MM` suffix.
    #[must_use]
    pub fn isoformat(self) -> String {
        let mut text = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        );
        if self.microsecond != 0 {
            text.push_str(&format!(".{:06}", self.microsecond));
        }
        if let Some(offset) = self.offset_seconds {
            let sign = if offset < 0 { '-' } else { '+' };
            let magnitude = offset.abs();
            text.push(sign);
            text.push_str(&format!(
                "{:02}:{:02}",
                magnitude / 3_600,
                (magnitude % 3_600) / 60
            ));
        }
        text
    }
}

/// Days from 1970-01-01 to the given civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Whether the civil date exists.
fn is_valid_date(year: i64, month: i64, day: i64) -> bool {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    day <= days_in_month(year, month)
}

/// The number of days in a civil month.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// Python's `datetime.fromisoformat(str(value).replace("Z", "+00:00"))`, with
/// its `ValueError` unwound to `None` and its `if not value` guard kept.
///
/// Non-string truthy values are converted with [`py_text`] like Python's
/// `str()`; none of them spell a datetime.
#[must_use]
pub fn parse_dt(value: &Value) -> Option<DateTime> {
    if !is_truthy(value) {
        return None;
    }
    let text = py_text(value).replace('Z', "+00:00");
    parse_isoformat(&text)
}

/// `datetime.fromisoformat` for the extended-format spellings a producer emits.
///
/// Accepted: `YYYY-MM-DD`, an optional `T`/`t`/space separator, `HH:MM` with
/// optional `:SS` and `.ffffff`, and an optional `±HH`, `±HHMM` or `±HH:MM`
/// offset (`Z` has already been rewritten by [`parse_dt`]). Basic-format
/// (`20260813T000000`), week and ordinal dates, and second-level offsets are
/// rejected; see the crate README for that boundary.
#[must_use]
pub fn parse_isoformat(text: &str) -> Option<DateTime> {
    let characters: Vec<char> = text.chars().collect();
    if characters.len() < 10 || characters[4] != '-' || characters[7] != '-' {
        return None;
    }
    let year = i64::from(read_digits(&characters, 0, 4)?);
    let month = i64::from(read_digits(&characters, 5, 2)?);
    let day = i64::from(read_digits(&characters, 8, 2)?);
    if !is_valid_date(year, month, day) {
        return None;
    }
    let mut parsed = DateTime {
        year: i32::try_from(year).ok()?,
        month: u32::try_from(month).ok()?,
        day: u32::try_from(day).ok()?,
        hour: 0,
        minute: 0,
        second: 0,
        microsecond: 0,
        offset_seconds: None,
    };
    if characters.len() == 10 {
        return Some(parsed);
    }
    if !matches!(characters[10], 'T' | 't' | ' ') {
        return None;
    }
    let mut index = 11;
    parsed.hour = read_digits(&characters, index, 2)?;
    index += 2;
    if characters.get(index) != Some(&':') {
        return None;
    }
    index += 1;
    parsed.minute = read_digits(&characters, index, 2)?;
    index += 2;
    if characters.get(index) == Some(&':') {
        index += 1;
        parsed.second = read_digits(&characters, index, 2)?;
        index += 2;
        if matches!(characters.get(index), Some(&'.' | &',')) {
            index += 1;
            parsed.microsecond = read_fraction(&characters, &mut index)?;
        }
    }
    if parsed.hour > 23 || parsed.minute > 59 || parsed.second > 59 {
        return None;
    }
    if let Some(character) = characters.get(index) {
        parsed.offset_seconds = Some(read_offset(&characters, &mut index, *character)?);
    }
    if index == characters.len() {
        Some(parsed)
    } else {
        None
    }
}

/// Read exactly `length` ASCII digits as an unsigned number.
fn read_digits(characters: &[char], start: usize, length: usize) -> Option<u32> {
    let digits = characters.get(start..start.checked_add(length)?)?;
    let mut value = 0_u32;
    for character in digits {
        if !character.is_ascii_digit() {
            return None;
        }
        value = value * 10 + (*character as u32 - u32::from(b'0'));
    }
    Some(value)
}

/// Read a fractional second, truncating beyond microseconds like Python.
fn read_fraction(characters: &[char], index: &mut usize) -> Option<u32> {
    let mut digits = Vec::new();
    while let Some(character) = characters.get(*index) {
        if !character.is_ascii_digit() {
            break;
        }
        digits.push(*character);
        *index += 1;
    }
    if digits.is_empty() {
        return None;
    }
    digits.truncate(6);
    while digits.len() < 6 {
        digits.push('0');
    }
    read_digits(&digits, 0, 6)
}

/// Read the `±HH`, `±HHMM` or `±HH:MM` offset starting at `index`.
fn read_offset(characters: &[char], index: &mut usize, sign: char) -> Option<i32> {
    let direction = match sign {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    *index += 1;
    let hours = read_digits(characters, *index, 2)?;
    *index += 2;
    let mut minutes = 0;
    if characters.get(*index) == Some(&':') {
        *index += 1;
        minutes = read_digits(characters, *index, 2)?;
        *index += 2;
    } else if *index + 2 <= characters.len() {
        minutes = read_digits(characters, *index, 2)?;
        *index += 2;
    }
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(direction * (i32::try_from(hours).ok()? * 3_600 + i32::try_from(minutes).ok()? * 60))
}

/// Python's `max(0, int((now - generated_at).total_seconds()))`, without the
/// clamp.
///
/// Returns `None` where Python raises `TypeError` because one datetime is naive
/// and the other aware. `int()` truncates toward zero, which is what integer
/// division of the exact microsecond difference does.
#[must_use]
pub fn age_seconds(now: DateTime, generated_at: DateTime) -> Option<i64> {
    if now.is_aware() != generated_at.is_aware() {
        return None;
    }
    let difference = now.utc_microseconds() - generated_at.utc_microseconds();
    i64::try_from(difference / 1_000_000).ok()
}

// ---------------------------------------------------------------------------
// Candidate state
// ---------------------------------------------------------------------------

/// Python's `candidate_state(issue)`.
///
/// The precedence is the contract the selector depends on: a human-owned issue
/// is never promoted, a split-required issue never reaches the ready queue, and
/// a blocked issue stays blocked even after the age boost raised it.
#[must_use]
pub fn candidate_state(issue: &Map<String, Value>) -> &'static str {
    let metadata = issue.get("metadata").and_then(Value::as_object);
    let field = |key: &str| metadata.and_then(|entries| entries.get(key));
    if field("work_owner").and_then(Value::as_str) == Some(WORK_OWNER_HUMAN) {
        return STATE_HUMAN_OWNED;
    }
    if field("work_unit_split_required").and_then(Value::as_bool) == Some(true) {
        return STATE_SPLIT_REQUIRED;
    }
    if issue.get("status").and_then(Value::as_str) == Some(STATE_BLOCKED)
        || field("waiting_on").is_some_and(is_truthy)
        || field("blocked_reason").is_some_and(is_truthy)
    {
        return STATE_BLOCKED;
    }
    if contains_blocked_marker(&candidate_text(issue)) {
        return STATE_BLOCKED;
    }
    if field("age_boosted").and_then(Value::as_bool) == Some(true) {
        return STATE_AGE_BOOSTED;
    }
    STATE_READY
}

/// Python's `f"{issue.get('title') or ''}\n{issue.get('description') or ''}".lower()`.
fn candidate_text(issue: &Map<String, Value>) -> String {
    let title = py_text_or_empty(issue.get("title"));
    let description = py_text_or_empty(issue.get("description"));
    format!("{title}\n{description}").to_lowercase()
}

/// Python's `compact_issue(issue)`: only the non-`None` `ISSUE_FIELDS` values,
/// plus the state the index stores.
#[must_use]
pub fn compact_issue(issue: &Map<String, Value>) -> Map<String, Value> {
    let mut compact = Map::new();
    for key in ISSUE_FIELDS {
        if let Some(value) = issue.get(key).filter(|value| !value.is_null()) {
            compact.insert(key.to_owned(), value.clone());
        }
    }
    compact.insert(
        "candidate_index_state".to_owned(),
        Value::String(candidate_state(issue).to_owned()),
    );
    compact
}

/// Python's `candidate_index_refresh_is_complete`.
///
/// True only when the refresh did not stop early and observed every status the
/// index stores. An empty `early_stop_reason` counts as no early stop, because
/// Python tests it for truthiness.
#[must_use]
pub fn candidate_index_refresh_is_complete(
    early_stop_reason: Option<&Value>,
    statuses_scanned: &[Value],
) -> bool {
    if early_stop_reason.is_some_and(is_truthy) {
        return false;
    }
    let scanned: Vec<&str> = statuses_scanned.iter().filter_map(Value::as_str).collect();
    INDEX_STATUSES.iter().all(|status| scanned.contains(status))
}

// ---------------------------------------------------------------------------
// Cache load
// ---------------------------------------------------------------------------

/// What [`load_candidate_index`] read out of the cache text.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadResult {
    /// The cached rows, every non-object entry dropped.
    pub rows: Vec<Value>,
    /// One of [`LOAD_MISS`], [`LOAD_INVALID`], [`LOAD_STALE`] or [`LOAD_HIT`].
    pub status: &'static str,
    /// The clamped age in seconds, or `None` when the text was not readable.
    pub age_seconds: Option<i64>,
    /// The `state_counts` the document carried, never recomputed here.
    pub state_counts: Map<String, Value>,
}

impl LoadResult {
    /// The four-tuple Python returns, under names.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "rows": self.rows,
            "status": self.status,
            "age_seconds": self.age_seconds,
            "state_counts": Value::Object(self.state_counts.clone()),
        })
    }

    /// A `miss` or `invalid` result, both of which carry no rows.
    fn unreadable(status: &'static str) -> Self {
        Self {
            rows: Vec::new(),
            status,
            age_seconds: None,
            state_counts: Map::new(),
        }
    }
}

/// Python's `load_candidate_index`, over supplied JSON text instead of a path.
///
/// `cache_exists` replaces `path.exists()`, and `payload` is the text
/// `path.read_text()` would have returned. Every Python exception inside the
/// `try` (`OSError`, `JSONDecodeError`, `TypeError`, `ValueError`, and the
/// `AttributeError` a non-object document raises) unwinds to `invalid`, exactly
/// like the original.
#[must_use]
pub fn load_candidate_index(
    payload: Option<&str>,
    cache_exists: bool,
    now: DateTime,
    ttl_minutes: i64,
) -> LoadResult {
    if !cache_exists {
        return LoadResult::unreadable(LOAD_MISS);
    }
    let Some(document) = payload.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    let Some(document) = document.as_object() else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    let Some(generated_at) = document.get("generated_at").and_then(parse_dt) else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    if !schema_version_matches(document.get("schema_version")) {
        return LoadResult::unreadable(LOAD_INVALID);
    }
    let Some(age) = age_seconds(now, generated_at) else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    let age = age.max(0);
    // `dict(payload.get("state_counts") or {})` is evaluated before either
    // branch returns, so a state_counts block Python cannot copy is `invalid`
    // even when the cache is stale.
    let Some(state_counts) = copied_state_counts(document.get("state_counts")) else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    if age > ttl_minutes.max(0).saturating_mul(60) {
        return LoadResult {
            rows: Vec::new(),
            status: LOAD_STALE,
            age_seconds: Some(age),
            state_counts,
        };
    }
    let Some(rows) = cached_rows(document.get("issues")) else {
        return LoadResult::unreadable(LOAD_INVALID);
    };
    LoadResult {
        rows,
        status: LOAD_HIT,
        age_seconds: Some(age),
        state_counts,
    }
}

/// Python's `payload.get("schema_version") != 1`.
///
/// `1.0 == 1` and `True == 1` in Python, so both pass the gate there and here.
fn schema_version_matches(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(boolean)) => *boolean,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float == 1.0),
        _ => false,
    }
}

/// Python's `dict(payload.get("state_counts") or {})`.
///
/// A missing, null or otherwise falsy block copies to an empty map. A list of
/// two-element lists is what `dict()` accepts as well. Anything else is the
/// `TypeError`/`ValueError` that makes the load `invalid`.
fn copied_state_counts(value: Option<&Value>) -> Option<Map<String, Value>> {
    match value {
        None => Some(Map::new()),
        Some(value) if !is_truthy(value) => Some(Map::new()),
        Some(Value::Object(entries)) => Some(entries.clone()),
        Some(Value::Array(pairs)) => {
            let mut copied = Map::new();
            for pair in pairs {
                let Value::Array(pair) = pair else {
                    return None;
                };
                let [key, value] = pair.as_slice() else {
                    return None;
                };
                let Value::String(key) = key else {
                    return None;
                };
                copied.insert(key.clone(), value.clone());
            }
            Some(copied)
        }
        Some(_) => None,
    }
}

/// Python's `[row for row in (value or []) if isinstance(row, dict)]`.
///
/// `None` is the `TypeError` a truthy number or bool raises there, which makes
/// a fresh load `invalid`. Iterating a str or an object yields strings and no
/// dict, so those read as an empty row list.
fn cached_rows(value: Option<&Value>) -> Option<Vec<Value>> {
    match value {
        None => Some(Vec::new()),
        Some(Value::Array(rows)) => {
            Some(rows.iter().filter(|row| row.is_object()).cloned().collect())
        }
        Some(value) if is_truthy(value) => match value {
            Value::String(_) | Value::Object(_) => Some(Vec::new()),
            _ => None,
        },
        Some(_) => Some(Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Cache save
// ---------------------------------------------------------------------------

/// What [`save_candidate_index`] hands back to the caller that owns the write.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveResult {
    /// The document the caller would write: `schema_version`, `generated_at`,
    /// `state_counts`, `issues`.
    pub payload: Value,
    /// Python's return value, the state counts of the rows kept.
    pub state_counts: Map<String, Value>,
}

/// Python's `save_candidate_index`, without the write.
///
/// Only issues whose status is one of [`INDEX_STATUSES`] are cached, each
/// compacted by [`compact_issue`]. The caller writes `payload`; `generated_at`
/// is `now.isoformat()`, so it keeps the offset the request supplied.
///
/// # Errors
///
/// A non-object entry in `issues` is a request that does not match the input
/// shape: Python raises `AttributeError` on `issue.get`.
pub fn save_candidate_index(now: DateTime, issues: &[Value]) -> Result<SaveResult, OpsError> {
    let mut rows = Vec::new();
    let mut state_counts = Map::new();
    for issue in issues {
        let Some(issue) = issue.as_object() else {
            return Err(OpsError::invalid_request("issues must contain objects"));
        };
        if !issue
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| INDEX_STATUSES.contains(&status))
        {
            continue;
        }
        let row = compact_issue(issue);
        count_state(&mut state_counts, &row);
        rows.push(Value::Object(row));
    }
    Ok(SaveResult {
        payload: json!({
            "schema_version": SCHEMA_VERSION,
            "generated_at": now.isoformat(),
            "state_counts": Value::Object(state_counts.clone()),
            "issues": rows,
        }),
        state_counts,
    })
}

/// Python's `state_counts[state] = state_counts.get(state, 0) + 1` for a row.
///
/// The state key is `str(row.get("candidate_index_state") or "unknown")`, so a
/// missing *or* falsy state lands in the `unknown` bucket.
fn count_state(state_counts: &mut Map<String, Value>, row: &Map<String, Value>) {
    let state = row
        .get("candidate_index_state")
        .filter(|value| is_truthy(value))
        .map_or_else(|| STATE_UNKNOWN.to_owned(), py_text);
    let next = state_counts
        .get(&state)
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .saturating_add(1);
    state_counts.insert(state, Value::from(next));
}

// ---------------------------------------------------------------------------
// Cache repair after apply
// ---------------------------------------------------------------------------

/// What [`update_candidate_index_after_apply`] hands back to the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateResult {
    /// The repaired document, or `None` when the pass changed nothing and the
    /// caller must not write.
    pub payload: Option<Value>,
    /// The recomputed state counts, or empty when nothing changed.
    pub state_counts: Map<String, Value>,
    /// Python's return value: whether the cache needed the repair at all.
    pub changed: bool,
}

impl UpdateResult {
    /// The unchanged result, which is also what a missing cache reports.
    fn unchanged() -> Self {
        Self {
            payload: None,
            state_counts: Map::new(),
            changed: false,
        }
    }
}

/// Python's `update_candidate_index_after_apply`, without the write.
///
/// Best-effort cache repair after an authoritative apply: promoted issues are
/// dropped, age-boosted issues gain `metadata.age_boosted` and the
/// `age_boosted` state, and the counts are recomputed. `cache_exists` is
/// Python's `path.exists()`: a missing cache is never created, so the pass
/// reports unchanged without looking at the text.
///
/// Every Python exception in the `try` block unwinds to unchanged, including
/// the `AttributeError` of a non-object document and the `TypeError` of a
/// truthy non-list `issues` value.
#[must_use]
pub fn update_candidate_index_after_apply(
    payload: Option<&str>,
    cache_exists: bool,
    promoted_issue_ids: &[&str],
    age_boosted_issue_ids: &[&str],
) -> UpdateResult {
    if !cache_exists {
        return UpdateResult::unchanged();
    }
    let Some(document) = payload.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return UpdateResult::unchanged();
    };
    let Some(document) = document.as_object() else {
        return UpdateResult::unchanged();
    };
    let mut updated = Vec::new();
    let mut changed = false;
    for mut row in repair_rows(document.get("issues")) {
        let issue_id = py_text_or_empty(row.get("id"));
        if promoted_issue_ids.contains(&issue_id.as_str()) {
            changed = true;
            continue;
        }
        if age_boosted_issue_ids.contains(&issue_id.as_str()) {
            let mut metadata = row
                .get("metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            metadata.insert("age_boosted".to_owned(), Value::Bool(true));
            row.insert("metadata".to_owned(), Value::Object(metadata));
            row.insert(
                "candidate_index_state".to_owned(),
                Value::String(STATE_AGE_BOOSTED.to_owned()),
            );
            changed = true;
        }
        updated.push(Value::Object(row));
    }
    if !changed {
        return UpdateResult::unchanged();
    }
    let mut state_counts = Map::new();
    for row in &updated {
        if let Some(row) = row.as_object() {
            count_state(&mut state_counts, row);
        }
    }
    let mut document = document.clone();
    document.insert("issues".to_owned(), Value::Array(updated));
    document.insert(
        "state_counts".to_owned(),
        Value::Object(state_counts.clone()),
    );
    UpdateResult {
        payload: Some(Value::Object(document)),
        state_counts,
        changed: true,
    }
}

/// Python's `[row for row in (payload.get("issues") or []) if isinstance(row, dict)]`
/// for the repair pass, which needs the row mutable.
fn repair_rows(value: Option<&Value>) -> Vec<Map<String, Value>> {
    match value {
        Some(Value::Array(rows)) => rows.iter().filter_map(Value::as_object).cloned().collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Stdio request handling
// ---------------------------------------------------------------------------

/// Handle one request document.
///
/// The request names its operation in `op`:
///
/// - `index_contract` takes nothing and reports [`INDEX_STATUSES`],
///   [`ISSUE_FIELDS`] and [`DEFAULT_INDEX_TTL_MINUTES`];
/// - `candidate_state` reads `issue`;
/// - `compact_issue` reads `issue`;
/// - `candidate_index_refresh_is_complete` reads `early_stop_reason` and
///   `statuses_scanned`;
/// - `load_candidate_index` reads `cache_exists`, `payload`, `now` and
///   `ttl_minutes`;
/// - `save_candidate_index` reads `now` and `issues`;
/// - `update_candidate_index_after_apply` reads `cache_exists`, `payload`,
///   `promoted_issue_ids` and `age_boosted_issue_ids`.
///
/// Field names match the Python arguments and dict keys, so a shadow comparison
/// is a plain JSON comparison. `payload` is the cache text `path.read_text()`
/// would have returned, or `null` when the cache does not exist.
///
/// # Errors
///
/// A request whose shape this port cannot read is [`OpsError::invalid_request`].
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "index_contract" => Ok(json!({
            "index_statuses": INDEX_STATUSES,
            "issue_fields": ISSUE_FIELDS,
            "default_index_ttl_minutes": DEFAULT_INDEX_TTL_MINUTES,
        })),
        "candidate_state" => Ok(Value::String(
            candidate_state(required_issue(object)?).to_owned(),
        )),
        "compact_issue" => Ok(Value::Object(compact_issue(required_issue(object)?))),
        "candidate_index_refresh_is_complete" => {
            Ok(Value::Bool(candidate_index_refresh_is_complete(
                present(object.get("early_stop_reason")),
                required_array(object, "statuses_scanned")?,
            )))
        }
        "load_candidate_index" => Ok(load_candidate_index(
            optional_text(object, "payload")?,
            optional_bool(object, "cache_exists")?,
            required_datetime(object, "now")?,
            required_integer(object, "ttl_minutes")?,
        )
        .to_json()),
        "save_candidate_index" => {
            let saved = save_candidate_index(
                required_datetime(object, "now")?,
                required_array(object, "issues")?,
            )?;
            Ok(json!({
                "payload": saved.payload,
                "state_counts": Value::Object(saved.state_counts),
            }))
        }
        "update_candidate_index_after_apply" => {
            let promoted = required_string_array(object, "promoted_issue_ids")?;
            let age_boosted = required_string_array(object, "age_boosted_issue_ids")?;
            let promoted: Vec<&str> = promoted.iter().map(String::as_str).collect();
            let age_boosted: Vec<&str> = age_boosted.iter().map(String::as_str).collect();
            let updated = update_candidate_index_after_apply(
                optional_text(object, "payload")?,
                optional_bool(object, "cache_exists")?,
                &promoted,
                &age_boosted,
            );
            Ok(json!({
                "payload": updated.payload,
                "state_counts": Value::Object(updated.state_counts),
                "changed": updated.changed,
            }))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

/// The `issue` request field, which a request must spell as an object.
fn required_issue(object: &Map<String, Value>) -> Result<&Map<String, Value>, OpsError> {
    object
        .get("issue")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("issue must be an object"))
}

/// A request field that must be an array.
fn required_array<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Vec<Value>, OpsError> {
    object
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array")))
}

/// A request field that must be an array of strings.
fn required_string_array(object: &Map<String, Value>, key: &str) -> Result<Vec<String>, OpsError> {
    let items = required_array(object, key)?;
    items
        .iter()
        .map(|item| {
            item.as_str().map(str::to_owned).ok_or_else(|| {
                OpsError::invalid_request(format!("{key} must contain only strings"))
            })
        })
        .collect()
}

/// A request field that must be an ISO-8601 datetime.
fn required_datetime(object: &Map<String, Value>, key: &str) -> Result<DateTime, OpsError> {
    let value = present(object.get(key))
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))?;
    parse_dt(value)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an ISO-8601 datetime")))
}

/// A request field that must be an integer.
fn required_integer(object: &Map<String, Value>, key: &str) -> Result<i64, OpsError> {
    object
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an integer")))
}

/// A request field that is cache text or `null`.
fn optional_text<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be a string or null"
        ))),
    }
}

/// A request field that is a boolean flag, false when absent.
fn optional_bool(object: &Map<String, Value>, key: &str) -> Result<bool, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be a boolean"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(value: Value) -> serde_json::Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn truthiness_matches_python() {
        assert!(!is_truthy(&Value::Null));
        assert!(!is_truthy(&json!(false)));
        assert!(!is_truthy(&json!(0)));
        assert!(!is_truthy(&json!(0.0)));
        assert!(!is_truthy(&json!("")));
        assert!(!is_truthy(&json!([])));
        assert!(!is_truthy(&json!({})));
        assert!(is_truthy(&json!("0")));
        assert!(is_truthy(&json!(-1)));
    }

    #[test]
    fn blocked_marker_accepts_both_colons() {
        assert!(contains_blocked_marker("blocked: waiting"));
        assert!(contains_blocked_marker("title\nblocked\u{ff1a} waiting"));
        assert!(contains_blocked_marker("title\n  waiting on : x"));
        assert!(!contains_blocked_marker("title blocked: same line"));
        assert!(!contains_blocked_marker("title\nblocked by x"));
    }

    #[test]
    fn blocked_marker_needs_a_line_start() {
        assert!(contains_blocked_marker("blocked: at the very start"));
        assert!(contains_blocked_marker(
            "head\n\n\nblocked: after blank lines"
        ));
        assert!(!contains_blocked_marker(
            "head blocked: not at a line start"
        ));
    }

    #[test]
    fn parse_dt_keeps_pythons_guards() {
        assert_eq!(parse_dt(&Value::Null), None);
        assert_eq!(parse_dt(&json!("")), None);
        assert_eq!(parse_dt(&json!("nope")), None);
        assert_eq!(parse_dt(&json!("2026-13-01")), None);
        assert_eq!(parse_dt(&json!("2026-02-30")), None);
        let utc = parse_dt(&json!("2026-08-13T00:00:00Z")).unwrap();
        assert_eq!(utc.offset_seconds, Some(0));
        assert_eq!(utc.isoformat(), "2026-08-13T00:00:00+00:00");
        let naive = parse_dt(&json!("2026-08-13")).unwrap();
        assert!(!naive.is_aware());
        assert_eq!(naive.isoformat(), "2026-08-13T00:00:00");
    }

    #[test]
    fn parse_dt_truncates_fraction_and_keeps_offset() {
        let parsed = parse_dt(&json!("2026-08-13T12:34:56.123456789+09:00")).unwrap();
        assert_eq!(parsed.microsecond, 123_456);
        assert_eq!(parsed.isoformat(), "2026-08-13T12:34:56.123456+09:00");
        assert_eq!(parsed.offset_seconds, Some(9 * 3_600));
    }

    #[test]
    fn age_needs_matching_awareness() {
        let aware = parse_dt(&json!("2026-08-13T00:00:00+00:00")).unwrap();
        let naive = parse_dt(&json!("2026-08-13T00:00:00")).unwrap();
        assert_eq!(age_seconds(aware, naive), None);
        assert_eq!(age_seconds(aware, aware), Some(0));
    }

    #[test]
    fn candidate_state_precedence_puts_blocked_above_age_boosted() {
        let blocked = issue(json!({
            "status": "blocked",
            "metadata": {"age_boosted": true},
        }));
        assert_eq!(candidate_state(&blocked), STATE_BLOCKED);
        let boosted = issue(json!({
            "status": "backlog",
            "metadata": {"age_boosted": true},
        }));
        assert_eq!(candidate_state(&boosted), STATE_AGE_BOOSTED);
    }

    #[test]
    fn non_object_metadata_reads_as_empty() {
        let bare = issue(json!({"status": "backlog", "metadata": "not an object"}));
        assert_eq!(candidate_state(&bare), STATE_READY);
    }

    #[test]
    fn refresh_needs_both_statuses_and_no_early_stop() {
        let both = vec![json!("blocked"), json!("backlog")];
        assert!(candidate_index_refresh_is_complete(None, &both));
        assert!(candidate_index_refresh_is_complete(Some(&json!("")), &both));
        assert!(!candidate_index_refresh_is_complete(
            Some(&json!("max_issues_scanned")),
            &both
        ));
        assert!(!candidate_index_refresh_is_complete(
            None,
            &vec![json!("todo"), json!("blocked")]
        ));
    }

    #[test]
    fn load_reports_miss_invalid_stale_and_hit() {
        let now = parse_dt(&json!("2026-08-13T00:00:00+00:00")).unwrap();
        assert_eq!(
            load_candidate_index(None, false, now, 120).status,
            LOAD_MISS
        );
        assert_eq!(
            load_candidate_index(Some("not json"), true, now, 120).status,
            LOAD_INVALID
        );
        let stale = load_candidate_index(
            Some(r#"{"schema_version":1,"generated_at":"2026-08-12T00:00:00Z","issues":[]}"#),
            true,
            now,
            60,
        );
        assert_eq!(stale.status, LOAD_STALE);
        assert_eq!(stale.age_seconds, Some(86_400));
        let hit = load_candidate_index(
            Some(r#"{"schema_version":1,"generated_at":"2026-08-12T23:30:00Z","issues":[]}"#),
            true,
            now,
            60,
        );
        assert_eq!(hit.status, LOAD_HIT);
        assert_eq!(hit.age_seconds, Some(1_800));
    }

    #[test]
    fn load_clamps_a_future_generated_at_to_zero() {
        let now = parse_dt(&json!("2026-08-13T00:00:00+00:00")).unwrap();
        let result = load_candidate_index(
            Some(r#"{"schema_version":1,"generated_at":"2026-08-14T00:00:00Z","issues":[]}"#),
            true,
            now,
            120,
        );
        assert_eq!(result.status, LOAD_HIT);
        assert_eq!(result.age_seconds, Some(0));
    }

    #[test]
    fn save_keeps_only_index_statuses() {
        let now = parse_dt(&json!("2026-08-13T00:00:00+00:00")).unwrap();
        let saved = save_candidate_index(
            now,
            &[
                json!({"id": "1", "status": "backlog", "comments": ["dropped"]}),
                json!({"id": "2", "status": "todo"}),
            ],
        )
        .unwrap();
        assert_eq!(
            saved.state_counts,
            Map::from_iter([("ready".to_owned(), json!(1))])
        );
        assert_eq!(saved.payload["issues"].as_array().unwrap().len(), 1);
        assert!(saved.payload["issues"][0].get("comments").is_none());
        assert_eq!(
            saved.payload["generated_at"],
            json!("2026-08-13T00:00:00+00:00")
        );
    }

    #[test]
    fn update_never_creates_a_missing_cache() {
        let updated = update_candidate_index_after_apply(None, false, &["1"], &[]);
        assert!(!updated.changed);
        assert_eq!(updated.payload, None);
        assert!(updated.state_counts.is_empty());
    }

    #[test]
    fn update_reports_the_unknown_bucket() {
        let updated = update_candidate_index_after_apply(
            Some(r#"{"schema_version":1,"issues":[{"id":"9"}]}"#),
            true,
            &["1"],
            &["2"],
        );
        assert!(!updated.changed);
        let dropped = update_candidate_index_after_apply(
            Some(r#"{"schema_version":1,"issues":[{"id":"1"},{"id":"9"}]}"#),
            true,
            &["1"],
            &[],
        );
        assert!(dropped.changed);
        assert_eq!(
            dropped.state_counts,
            Map::from_iter([("unknown".to_owned(), json!(1))])
        );
        assert_eq!(dropped.payload.unwrap()["issues"], json!([{"id": "9"}]));
    }

    #[test]
    fn update_marks_age_boosted_and_drops_promoted() {
        let updated = update_candidate_index_after_apply(
            Some(r#"{"schema_version":1,"issues":[{"id":"1"},{"id":"2","metadata":{}}]}"#),
            true,
            &["1"],
            &["2"],
        );
        assert!(updated.changed);
        let payload = updated.payload.unwrap();
        assert_eq!(payload["issues"].as_array().unwrap().len(), 1);
        assert_eq!(payload["issues"][0]["metadata"]["age_boosted"], json!(true));
        assert_eq!(
            payload["issues"][0]["candidate_index_state"],
            json!("age_boosted")
        );
        assert_eq!(payload["state_counts"], json!({"age_boosted": 1}));
    }

    #[test]
    fn handle_rejects_an_unknown_op() {
        let error = handle(json!({"op": "nope"})).unwrap_err();
        assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
    }

    #[test]
    fn handle_reports_the_contract() {
        let contract = handle(json!({"op": "index_contract"})).unwrap();
        assert_eq!(contract["index_statuses"], json!(["backlog", "blocked"]));
        assert_eq!(contract["default_index_ttl_minutes"], json!(120));
        assert_eq!(contract["issue_fields"].as_array().unwrap().len(), 12);
    }
}
