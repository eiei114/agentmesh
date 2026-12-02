//! Read-only review-repair continuation planning, ported from the vault's
//! `4_Project/Multica-Agent-Strategy/Scripts/resume-review-repairs.py`.
//!
//! The ported slice plans and never resumes anything. It reads issue rows, run
//! rows, a continuation state and a journal snapshot that the caller already
//! loaded, and returns the same decisions, reason strings and health findings
//! as `canonical_body`, `latest_completed`, `continuation_plan` and
//! `recovery_health`. Multica reads, the admission loop,
//! `continuation_body()` text delivery, the writer fence and every state or
//! journal write stay with the vault controller. Python remains the authority.
//!
//! Every reason string is Python's exact text; a source `ValueError` becomes a
//! kit `failed` error so a caller sees the same reason.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

/// Continuations allowed per source and repair before the budget is spent.
pub const MAX_ATTEMPTS: i64 = 2;
/// Hours a source must wait after a resumed continuation before the next one.
pub const COOLDOWN_HOURS: i64 = 6;

const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_MINUTE: i128 = 60 * MICROS_PER_SECOND;
const MICROS_PER_HOUR: i128 = 60 * MICROS_PER_MINUTE;
const MICROS_PER_DAY: i128 = 24 * MICROS_PER_HOUR;

/// Run statuses Python treats as finished worker history.
const TERMINAL_RUN_STATUSES: [&str; 7] = [
    "completed",
    "failed",
    "cancelled",
    "canceled",
    "aborted",
    "error",
    "timed_out",
];

/// Work owners Python's delivery safety gate accepts.
const AI_WORK_OWNERS: [&str; 3] = ["ai", "agent", "multica"];

/// Metadata keys that make an issue member-gated in Python's safety gate.
const PROTECTED_KEYS: [&str; 8] = [
    "production_allowed",
    "release_allowed",
    "requires_human_approval",
    "human_review_required",
    "risk_confirmation_required",
    "risk_selected",
    "breaking_change",
    "security_sensitive",
];

/// Reasons that never raise an attention finding on their own.
const QUIET_ATTENTION_REASONS: [&str; 2] = ["continuation_cooldown", "continuation_admission_full"];

/// An instant on the timeline Python's `datetime` uses, in microseconds since
/// the Unix epoch, plus whether the written timestamp carried an offset.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Stamp {
    micros: i128,
    offset_present: bool,
}

impl Stamp {
    /// Microseconds since 1970-01-01T00:00:00Z.
    #[must_use]
    pub fn micros(self) -> i128 {
        self.micros
    }

    /// Whether the written timestamp carried an offset. `latest_completed`
    /// rejects a stamp without one; `continuation_plan` accepts it.
    #[must_use]
    pub fn offset_present(self) -> bool {
        self.offset_present
    }
}

/// The current instant, what Python's `now_jst()` reads by default.
#[must_use]
pub fn now_stamp() -> Stamp {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i128::try_from(elapsed.as_micros()).unwrap_or(i128::MAX)
        });
    Stamp {
        micros,
        offset_present: true,
    }
}

/// Python's `datetime.isspace()`: Unicode whitespace plus the four ASCII
/// file/group/record/unit separators `char::is_whitespace` leaves out.
fn is_py_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
}

/// `canonical_body`: CRLF becomes LF, then the outer whitespace Python's
/// `str.strip()` removes. Inner text stays exact, so changed instructions never
/// compare equal.
#[must_use]
pub fn canonical_body(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .trim_matches(is_py_space)
        .to_owned()
}

/// Parse an ISO timestamp exactly as far as this port needs it.
///
/// Python reads these values with `datetime.fromisoformat(...).astimezone()`,
/// which accepts a very wide grammar. This is a strict, fail-closed subset of
/// that grammar, so a spelling Python reads and this parser rejects can only
/// reach the same "unknown time" branches the Python caller already has:
///
/// * extended `YYYY-MM-DD` and basic `YYYYMMDD` dates;
/// * exactly one non-digit character between the date and the time;
/// * `HH[:MM[:SS[.ffffff]]]` with consistent separators or the bare
///   `HH[MM[SS]]` spelling;
/// * a `.` or `,` fraction truncated to microseconds;
/// * `Z`, `+HH`, `+HHMM`, `+HH:MM` and second- or fraction-qualified offsets,
///   rejecting an offset of a day or more;
/// * hour `24` as the next midnight, which Python allows only with a zero
///   minute, second and fraction.
///
/// ISO week dates, non-ASCII separators and the `astimezone()` range limits are
/// not modelled. A value without an offset is read in the process local time
/// zone like Python's `astimezone()`, falling back to UTC where the platform
/// cannot report that offset.
#[must_use]
pub fn parse_stamp(text: &str) -> Option<Stamp> {
    if !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let (year, month, day, mut position) = parse_date(bytes)?;
    if position == bytes.len() {
        return build_stamp(Parts {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
            micros: 0,
            offset: None,
        });
    }
    // Python takes exactly one character, whatever it is, as the separator.
    if bytes[position].is_ascii_digit() {
        return None;
    }
    position += 1;
    let hour = digits(bytes, position, 2)?;
    position += 2;
    let mut minute = 0_i64;
    let mut second = 0_i64;
    let mut has_seconds = false;
    if bytes.get(position) == Some(&b':') {
        position += 1;
        minute = digits(bytes, position, 2)?;
        position += 2;
        if bytes.get(position) == Some(&b':') {
            position += 1;
            second = digits(bytes, position, 2)?;
            position += 2;
            has_seconds = true;
        }
    } else if bytes.get(position).is_some_and(u8::is_ascii_digit) {
        minute = digits(bytes, position, 2)?;
        position += 2;
        if bytes.get(position).is_some_and(u8::is_ascii_digit) {
            second = digits(bytes, position, 2)?;
            position += 2;
            has_seconds = true;
        }
    }
    let mut micros = 0_i64;
    if matches!(bytes.get(position), Some(b'.' | b',')) {
        // Python only reads a fraction after the seconds component.
        if !has_seconds {
            return None;
        }
        position += 1;
        micros = fraction(bytes, &mut position)?;
    }
    let offset = if position == bytes.len() {
        None
    } else {
        Some(parse_offset(bytes, &mut position)?)
    };
    build_stamp(Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        micros,
        offset,
    })
}

/// The date portion and the position just past it.
fn parse_date(bytes: &[u8]) -> Option<(i64, i64, i64, usize)> {
    let year = digits(bytes, 0, 4)?;
    if bytes.get(4) == Some(&b'-') {
        let month = digits(bytes, 5, 2)?;
        if bytes.get(7) != Some(&b'-') {
            return None;
        }
        let day = digits(bytes, 8, 2)?;
        Some((year, month, day, 10))
    } else {
        let month = digits(bytes, 4, 2)?;
        let day = digits(bytes, 6, 2)?;
        Some((year, month, day, 8))
    }
}

/// A `.`/`,` fraction of at least one digit, truncated to microseconds.
fn fraction(bytes: &[u8], position: &mut usize) -> Option<i64> {
    let mut value = 0_i64;
    let mut taken = 0_usize;
    let mut count = 0_usize;
    while let Some(&byte) = bytes.get(*position) {
        if !byte.is_ascii_digit() {
            break;
        }
        if taken < 6 {
            value = value * 10 + i64::from(byte - b'0');
            taken += 1;
        }
        count += 1;
        *position += 1;
    }
    if count == 0 {
        return None;
    }
    for _ in taken..6 {
        value *= 10;
    }
    Some(value)
}

/// A `Z` or signed offset, in microseconds east of UTC.
fn parse_offset(bytes: &[u8], position: &mut usize) -> Option<i128> {
    match bytes.get(*position) {
        Some(b'Z') => {
            *position += 1;
            (*position == bytes.len()).then_some(0)
        }
        Some(sign @ (b'+' | b'-')) => {
            *position += 1;
            let hours = digits(bytes, *position, 2)?;
            *position += 2;
            let mut minutes = 0_i64;
            let mut seconds = 0_i64;
            let mut micros = 0_i64;
            if bytes.get(*position) == Some(&b':') {
                *position += 1;
                minutes = digits(bytes, *position, 2)?;
                *position += 2;
                if bytes.get(*position) == Some(&b':') {
                    *position += 1;
                    seconds = digits(bytes, *position, 2)?;
                    *position += 2;
                    if matches!(bytes.get(*position), Some(b'.' | b',')) {
                        *position += 1;
                        micros = fraction(bytes, position)?;
                    }
                }
            } else if bytes.get(*position).is_some_and(u8::is_ascii_digit) {
                minutes = digits(bytes, *position, 2)?;
                *position += 2;
                if bytes.get(*position).is_some_and(u8::is_ascii_digit) {
                    seconds = digits(bytes, *position, 2)?;
                    *position += 2;
                    if matches!(bytes.get(*position), Some(b'.' | b',')) {
                        *position += 1;
                        micros = fraction(bytes, position)?;
                    }
                }
            }
            if *position != bytes.len() {
                return None;
            }
            let total = (i128::from(hours) * 3600 + i128::from(minutes) * 60 + i128::from(seconds))
                * MICROS_PER_SECOND
                + i128::from(micros);
            // `timezone()` accepts only offsets strictly inside one day.
            if total >= MICROS_PER_DAY {
                return None;
            }
            Some(if *sign == b'-' { -total } else { total })
        }
        _ => None,
    }
}

/// The components of one written timestamp.
struct Parts {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    micros: i64,
    offset: Option<i128>,
}

/// Validate the components and build the instant.
fn build_stamp(parts: Parts) -> Option<Stamp> {
    let Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        micros,
        offset,
    } = parts;
    let (year, month, day, hour) = if hour == 24 {
        // Python rolls a real month and a day the month contains forward and
        // rejects every other `24` value.
        if !(1..=12).contains(&month)
            || !(1..=days_in_month(year, month)).contains(&day)
            || minute != 0
            || second != 0
            || micros != 0
        {
            return None;
        }
        next_midnight(year, month, day)
    } else {
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        (year, month, day, hour)
    };
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    if day > days_in_month(year, month) {
        return None;
    }
    let wall = i128::from(days_from_civil(year, month, day)) * MICROS_PER_DAY
        + i128::from(hour) * MICROS_PER_HOUR
        + i128::from(minute) * MICROS_PER_MINUTE
        + i128::from(second) * MICROS_PER_SECOND
        + i128::from(micros);
    let offset_present = offset.is_some();
    let offset = offset.unwrap_or_else(local_offset_micros);
    Some(Stamp {
        micros: wall - offset,
        offset_present,
    })
}

/// The process time zone offset, as Python reads a timestamp that carries
/// none. `time` can only answer this soundly on some platforms; elsewhere the
/// value is read as UTC.
fn local_offset_micros() -> i128 {
    time::UtcOffset::current_local_offset().map_or(0, |offset| {
        i128::from(offset.whole_seconds()) * MICROS_PER_SECOND
    })
}

/// The next midnight after a day the month contains.
fn next_midnight(year: i64, month: i64, day: i64) -> (i64, i64, i64, i64) {
    let mut year = year;
    let mut month = month;
    let mut day = day + 1;
    if day > days_in_month(year, month) {
        day = 1;
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }
    (year, month, day, 0)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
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

/// Exactly `count` ASCII digits at `start` and the value they spell.
fn digits(bytes: &[u8], start: usize, count: usize) -> Option<i64> {
    let slice = bytes.get(start..start + count)?;
    let mut value = 0_i64;
    for byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
    }
    Some(value)
}

/// Python's `str.isascii()`-safe truthiness, used by the metadata helpers.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// `str(value)` for the scalars Python's metadata gates compare.
///
/// Python renders a list or dict as its `repr`, which never equals `true`, a
/// work-owner name or the managed-repair dedupe prefix, so a container answers
/// `None` here and every such comparison is false either way.
fn py_str(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("None".to_owned()),
        Value::Bool(flag) => Some(if *flag { "True" } else { "False" }.to_owned()),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(text.clone()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// `parse_metadata_value`: Multica stores some metadata as JSON text.
#[must_use]
pub fn parse_metadata_value(value: &Value) -> Value {
    let Value::String(text) = value else {
        return value.clone();
    };
    let trimmed = text.trim_matches(is_py_space);
    if trimmed.is_empty() {
        return Value::String(trimmed.to_owned());
    }
    if trimmed == "true" || trimmed == "false" {
        return Value::Bool(trimmed == "true");
    }
    let looks_like_json = (trimmed.starts_with('"') && trimmed.ends_with('"'))
        || trimmed.starts_with('[')
        || trimmed.starts_with('{');
    if looks_like_json {
        if let Ok(parsed) = serde_json::from_str(trimmed) {
            return parsed;
        }
        return value.clone();
    }
    value.clone()
}

/// `metadata`: one issue metadata value, decoded when it is stored as text.
#[must_use]
pub fn metadata(issue: &Value, key: &str, default: Value) -> Value {
    let issue = if issue.get("issue").is_some_and(Value::is_object) {
        &issue["issue"]
    } else {
        issue
    };
    let raw = parse_metadata_value(issue.get("metadata").unwrap_or(&Value::Null));
    let Value::Object(fields) = raw else {
        return default;
    };
    match fields.get(key) {
        Some(value) => parse_metadata_value(value),
        None => default,
    }
}

/// `safety_reason`: the member gate Python applies before recovering a queue.
#[must_use]
pub fn safety_reason(issue: &Value) -> Option<String> {
    let owner = metadata(issue, "work_owner", Value::Null);
    let owner = py_str(&owner).map(|text| text.to_lowercase());
    if !owner.is_some_and(|owner| AI_WORK_OWNERS.contains(&owner.as_str()))
        || issue.get("assignee_type").and_then(Value::as_str) == Some("member")
    {
        return Some("not_ai_owned".to_owned());
    }
    for key in PROTECTED_KEYS {
        let value = metadata(issue, key, Value::String(String::new()));
        if py_str(&value).is_some_and(|text| text.to_lowercase() == "true") {
            return Some(format!("protected:{key}"));
        }
    }
    if py_truthy(&metadata(issue, "waiting_on", Value::Null))
        || py_truthy(&metadata(issue, "blocked_reason", Value::Null))
    {
        return Some("issue_blocked".to_owned());
    }
    None
}

/// `latest_completed`: the one newest completed native run, or Python's reason.
///
/// Fails with `worker_history_not_completed`, `worker_history_time_unknown` or
/// `worker_history_not_unique_completed`. A stamp without an offset is
/// rejected here even though [`parse_stamp`] reads it for other callers.
pub fn latest_completed(rows: &[Value]) -> Result<Value, &'static str> {
    let terminal = rows.iter().all(|row| {
        row.is_object()
            && row
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| TERMINAL_RUN_STATUSES.contains(&status))
    });
    if rows.is_empty() || !terminal {
        return Err("worker_history_not_completed");
    }
    let mut stamps = Vec::with_capacity(rows.len());
    for row in rows {
        match row_time_text(row).and_then(parse_stamp) {
            Some(stamp) if stamp.offset_present() => stamps.push(stamp),
            // Native provenance must not read a bare local time.
            _ => return Err("worker_history_time_unknown"),
        }
    }
    let newest = stamps
        .iter()
        .map(|stamp| stamp.micros())
        .max()
        .expect("rows is not empty");
    let latest: Vec<usize> = stamps
        .iter()
        .enumerate()
        .filter(|(_, stamp)| stamp.micros() == newest)
        .map(|(index, _)| index)
        .collect();
    let row = &rows[latest[0]];
    if latest.len() != 1
        || row.get("status").and_then(Value::as_str) != Some("completed")
        || !row.get("id").and_then(Value::as_str).is_some_and(is_uuid)
    {
        return Err("worker_history_not_unique_completed");
    }
    Ok(row.clone())
}

/// `row.get("started_at") or row.get("created_at")`, when it is a string.
fn row_time_text(row: &Value) -> Option<&str> {
    let started = row.get("started_at").filter(|value| py_truthy(value));
    let chosen = started.or_else(|| row.get("created_at").filter(|value| py_truthy(value)));
    chosen.and_then(Value::as_str)
}

/// Python's `re.fullmatch` of the lowercase hex UUID pattern.
fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
}

/// `continuation_plan`: resume the existing repair, or hold with Python's
/// reason. `now` stands in for `now_jst()` so the decision is reproducible.
pub fn continuation_plan(snapshot: &Value, state: &Value, now: Stamp) -> Result<Value, OpsError> {
    let source = snapshot
        .get("source")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("snapshot.source must be an object"))?;
    let child = snapshot
        .get("child")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("snapshot.child must be an object"))?;
    let reason = snapshot
        .get("reason")
        .ok_or_else(|| OpsError::invalid_request("snapshot.reason is required"))?;
    if !state.is_object() {
        return Err(OpsError::invalid_request("state must be an object"));
    }
    let plan = json!({
        "source": source.get("identifier").cloned().unwrap_or(Value::Null),
        "child": child.get("identifier").cloned().unwrap_or(Value::Null),
        "reason": reason.clone(),
        "action": "attention_required",
    });
    if state.get("phase").and_then(Value::as_str) == Some("prepared") {
        return Ok(with_reason(plan, "continuation_outcome_unknown"));
    }
    let attempts = match state.get("attempts") {
        None => 0,
        Some(value) => match (value.as_u64(), value.as_i64()) {
            (Some(number), _) => i128::from(number),
            (None, Some(number)) => i128::from(number),
            // Python accepts only a real int: not a bool, not a float, not text.
            (None, None) => return Ok(with_reason(plan, "continuation_state_invalid")),
        },
    };
    if attempts < 0 {
        return Ok(with_reason(plan, "continuation_state_invalid"));
    }
    if attempts >= i128::from(MAX_ATTEMPTS) {
        return Ok(with_reason(plan, "continuation_budget_exhausted"));
    }
    if let Some(value) = state.get("resumed_at").filter(|value| py_truthy(value)) {
        let stamp = value.as_str().and_then(parse_stamp);
        let Some(stamp) = stamp else {
            return Ok(with_reason(plan, "continuation_state_invalid"));
        };
        if now.micros() - stamp.micros() < i128::from(COOLDOWN_HOURS) * MICROS_PER_HOUR {
            return Ok(with_reason(plan, "continuation_cooldown"));
        }
    }
    let run = snapshot
        .get("run")
        .ok_or_else(|| OpsError::invalid_request("snapshot.run is required"))?;
    if latest_completed(std::slice::from_ref(run)).is_err() {
        return Ok(with_reason(plan, "continuation_native_run_unverified"));
    }
    let mut plan = plan;
    plan["action"] = json!("resume_existing_repair");
    plan["attempt"] = json!(i64::try_from(attempts + 1).unwrap_or(MAX_ATTEMPTS));
    Ok(plan)
}

fn with_reason(mut plan: Value, reason: &str) -> Value {
    plan["reason"] = json!(reason);
    plan
}

/// One file of the recovery journal directory, as its name and raw text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalFile {
    /// File stem, the name without `.json`.
    pub stem: String,
    /// The file's exact text, parsed like `json.loads(read_text())`.
    pub text: String,
}

/// `recovery_health`: the read-only queue health of the recovery journal.
///
/// `files` stands in for the journal directory listing, so this port reads no
/// file. Any journal read or shape failure becomes the same
/// `repair_continuation_inventory_unknown` finding Python reports.
pub fn recovery_health(issues: &[Value], files: &[JournalFile]) -> Result<Value, OpsError> {
    if issues.iter().any(|issue| !issue.is_object()) {
        return Err(OpsError::invalid_request("issues must be objects"));
    }
    let sources: Vec<&Value> = issues
        .iter()
        .filter(|issue| {
            issue.get("status").and_then(Value::as_str) == Some("in_review")
                && py_truthy(&metadata(issue, "delivery_repair_count", json!(0)))
                && safety_reason(issue).is_none()
                && !py_str(&metadata(issue, "dedupe_key", Value::String(String::new())))
                    .is_some_and(|key| key.starts_with("managed-review-fix:"))
        })
        .collect();
    let mut findings: Vec<Value> = Vec::new();
    let supplied = issues.iter().any(|issue| {
        matches!(
            issue.get("status").and_then(Value::as_str),
            Some("todo" | "in_progress")
        )
    });
    if !sources.is_empty() && !supplied {
        findings.push(json!({
            "code": "repair_queue_supply_starved",
            "severity": "warning",
            "count": sources.len(),
            "detail": sources.iter().take(20).map(|issue| issue.get("identifier").cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
            "next_action": "既存修復の継続・引き渡し証拠とreview待ちを確認する。daemon再起動やDone水増しでは解消しない。",
        }));
    }
    let mut pending: Vec<Value> = Vec::new();
    if scan_journal(files, &mut pending, &mut findings).is_err() {
        findings.push(json!({
            "code": "repair_continuation_inventory_unknown",
            "severity": "warning",
            "detail": "private recovery journal unreadable",
            "next_action": "復旧journalの整合性を確認し、writeは停止する。",
        }));
    }
    Ok(json!({
        "source_count": sources.len(),
        "pending_unknown": pending.len(),
        "findings": findings,
    }))
}

/// Fold the journal files into `pending` and their findings, like Python's
/// single `try` block. Files sort by name and `latest`/`cursor` are read apart.
fn scan_journal(
    files: &[JournalFile],
    pending: &mut Vec<Value>,
    findings: &mut Vec<Value>,
) -> Result<(), ()> {
    let mut ordered: Vec<&JournalFile> = files
        .iter()
        .filter(|file| file.stem != "latest" && file.stem != "cursor")
        .collect();
    ordered.sort_by(|left, right| left.stem.cmp(&right.stem));
    for file in ordered {
        let value: Value = serde_json::from_str(&file.text).map_err(|_| ())?;
        if !value.is_object() {
            return Err(());
        }
        if value.get("phase").and_then(Value::as_str) == Some("prepared") {
            let key = value.get("source_key").cloned().unwrap_or(Value::Null);
            pending.push(if py_truthy(&key) {
                key
            } else {
                Value::String(file.stem.clone())
            });
        }
    }
    if !pending.is_empty() {
        findings.push(json!({
            "code": "repair_continuation_outcome_unknown",
            "severity": "warning",
            "count": pending.len(),
            "detail": pending.iter().take(20).cloned().collect::<Vec<_>>(),
            "next_action": "部分writeのnative readbackを確認する。journalを消して盲目的に再実行しない。",
        }));
    }
    let Some(latest) = files.iter().find(|file| file.stem == "latest") else {
        return Ok(());
    };
    let value: Value = serde_json::from_str(&latest.text).map_err(|_| ())?;
    if !value.is_object() {
        return Err(());
    }
    let rows = match value.get("attention_required") {
        None => Vec::new(),
        Some(Value::Array(rows)) => rows.clone(),
        Some(_) => return Err(()),
    };
    let mut attention = Vec::new();
    for row in rows {
        let Some(fields) = row.as_object() else {
            return Err(());
        };
        let reason = fields.get("reason").cloned().unwrap_or(Value::Null);
        if reason
            .as_str()
            .is_some_and(|reason| QUIET_ATTENTION_REASONS.contains(&reason))
        {
            continue;
        }
        attention.push(json!({
            "source": fields.get("source").cloned().unwrap_or(Value::Null),
            "child": fields.get("child").cloned().unwrap_or(Value::Null),
            "reason": reason,
        }));
    }
    if !attention.is_empty() {
        findings.push(json!({
            "code": "repair_continuation_needs_attention",
            "severity": "warning",
            "count": attention.len(),
            "detail": attention.iter().take(20).cloned().collect::<Vec<_>>(),
            "next_action": "具体的な未解決原因を調査する。既存修復数・継続回数のresetや自動fallbackはしない。",
        }));
    }
    Ok(())
}

/// Handle one stdio request document.
///
/// Operations: `canonical_body` (`body`), `latest_completed` (`rows`),
/// `continuation_plan` (`snapshot`, `state`, optional `now`) and
/// `recovery_health` (`issues`, optional `journal: {entries: [{stem, text}]}`).
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let fields = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let operation = fields
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match operation {
        "canonical_body" => {
            let body = fields
                .get("body")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("body must be a string"))?;
            Ok(Value::String(canonical_body(body)))
        }
        "latest_completed" => {
            let rows = fields
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("rows must be an array"))?;
            latest_completed(rows).map_err(OpsError::failed)
        }
        "continuation_plan" => {
            let snapshot = fields
                .get("snapshot")
                .ok_or_else(|| OpsError::invalid_request("snapshot is required"))?;
            let state = fields
                .get("state")
                .ok_or_else(|| OpsError::invalid_request("state is required"))?;
            let now = match fields.get("now") {
                None | Some(Value::Null) => now_stamp(),
                Some(Value::String(text)) => parse_stamp(text)
                    .ok_or_else(|| OpsError::invalid_request("now must be an ISO timestamp"))?,
                Some(_) => return Err(OpsError::invalid_request("now must be a string")),
            };
            continuation_plan(snapshot, state, now)
        }
        "recovery_health" => {
            let issues = fields
                .get("issues")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("issues must be an array"))?;
            let files = journal_files(fields.get("journal"))?;
            recovery_health(issues, &files)
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

/// The journal snapshot the caller loaded, in directory-name order.
fn journal_files(journal: Option<&Value>) -> Result<Vec<JournalFile>, OpsError> {
    let Some(journal) = journal.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let entries = journal
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("journal.entries must be an array"))?;
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        let fields = entry
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("journal entries must be objects"))?;
        let stem = fields
            .get("stem")
            .and_then(Value::as_str)
            .ok_or_else(|| OpsError::invalid_request("journal entry stem must be a string"))?;
        let text = fields
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| OpsError::invalid_request("journal entry text must be a string"))?;
        files.push(JournalFile {
            stem: stem.to_owned(),
            text: text.to_owned(),
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp_at(micros: i128) -> Stamp {
        Stamp {
            micros,
            offset_present: true,
        }
    }

    fn run(status: &str, started_at: Value, id: &str) -> Value {
        json!({ "status": status, "started_at": started_at, "id": id })
    }

    const UUID_A: &str = "01a22fb7-7746-78d5-9d50-492eb7343794";
    const UUID_B: &str = "3f0d1a52-8b1d-4c07-9e33-1f4b9c6d2a11";

    #[test]
    fn canonical_body_normalizes_crlf_and_strips_only_the_edges() {
        assert_eq!(canonical_body("  One\r\nTwo  \r\n"), "One\nTwo");
        assert_eq!(canonical_body("\u{1c}\u{a0}text\u{2003}\u{1f}"), "text");
        assert_eq!(canonical_body("inner  spaces\tstay"), "inner  spaces\tstay");
    }

    #[test]
    fn parse_stamp_accepts_the_python_spellings_it_models() {
        let zulu = parse_stamp("2026-01-01T10:00:00Z").expect("Z timestamp");
        assert!(zulu.offset_present());
        assert_eq!(
            zulu.micros(),
            parse_stamp("2026-01-01T19:00:00+09:00").unwrap().micros()
        );
        assert_eq!(
            zulu.micros(),
            parse_stamp("20260101T100000Z").unwrap().micros()
        );
        assert_eq!(
            zulu.micros(),
            parse_stamp("2026-01-01X10:00:00+00").unwrap().micros()
        );
        assert_eq!(
            parse_stamp("2026-01-01T10:00:00,5+0900").unwrap().micros(),
            zulu.micros() - MICROS_PER_HOUR * 9 + 500_000
        );
        assert_eq!(
            parse_stamp("2026-01-01T24:00:00Z").unwrap().micros(),
            parse_stamp("2026-01-02T00:00:00Z").unwrap().micros()
        );
        assert!(!parse_stamp("2026-01-01T10:00:00").unwrap().offset_present());
        assert_eq!(
            parse_stamp("2025-12-31T23:59:59.9999999Z")
                .unwrap()
                .micros()
                % MICROS_PER_SECOND,
            999_999
        );
    }

    #[test]
    fn parse_stamp_rejects_what_python_rejects() {
        for text in [
            " 2026-01-01T10:00:00Z",
            "2026-01-01T10:00:00Z ",
            "2026-01-01t10:00:00z",
            "2026-02-30",
            "2026-01-01T24:00:00.000001",
            "2026-01-01T10:00:00+24:00",
            "2026-01-01T10.5",
            "2026-01-01T10-00-00",
            "2026-01-0110:00:00",
            "not-a-date",
        ] {
            assert!(parse_stamp(text).is_none(), "{text} must not parse");
        }
    }

    #[test]
    fn latest_completed_reports_each_python_reason() {
        assert_eq!(
            latest_completed(&[]).unwrap_err(),
            "worker_history_not_completed"
        );
        assert_eq!(
            latest_completed(&[run("running", json!("2026-01-01T00:00:00Z"), UUID_A)]).unwrap_err(),
            "worker_history_not_completed"
        );
        assert_eq!(
            latest_completed(&[run("completed", json!("2026-01-01T00:00:00"), UUID_A)])
                .unwrap_err(),
            "worker_history_time_unknown"
        );
        assert_eq!(
            latest_completed(&[run(
                "completed",
                json!("2026-01-01T00:00:00Z"),
                "not-a-uuid"
            )])
            .unwrap_err(),
            "worker_history_not_unique_completed"
        );
        let tie = latest_completed(&[
            run("completed", json!("2026-01-01T00:00:00Z"), UUID_A),
            run("completed", json!("2026-01-01T09:00:00+09:00"), UUID_B),
        ]);
        assert_eq!(tie.unwrap_err(), "worker_history_not_unique_completed");
        assert_eq!(
            latest_completed(&[run("failed", json!("2026-01-01T00:00:00Z"), UUID_A)]).unwrap_err(),
            "worker_history_not_unique_completed"
        );
    }

    #[test]
    fn latest_completed_picks_the_newest_completed_run() {
        let rows = [
            run("completed", json!("2026-01-01T00:00:00Z"), UUID_A),
            run("failed", json!("2026-01-02T00:00:00Z"), UUID_B),
            json!({ "status": "completed", "created_at": "2026-01-03T00:00:00Z", "id": UUID_A }),
        ];
        let latest = latest_completed(&rows).expect("one newest completed run");
        assert_eq!(latest["created_at"], json!("2026-01-03T00:00:00Z"));
    }

    fn snapshot(reason: &str, started_at: Value) -> Value {
        json!({
            "source": { "identifier": "SYN-SOURCE" },
            "child": { "identifier": "SYN-REPAIR" },
            "reason": reason,
            "run": run("completed", started_at, UUID_A),
        })
    }

    #[test]
    fn continuation_plan_holds_before_it_resumes() {
        let ready = snapshot("handoff_incomplete", json!("2026-01-01T00:00:00Z"));
        let now = stamp_at(parse_stamp("2026-01-02T00:00:00Z").unwrap().micros());
        let plan = continuation_plan(&ready, &json!({}), now).unwrap();
        assert_eq!(plan["action"], json!("resume_existing_repair"));
        assert_eq!(plan["attempt"], json!(1));
        assert_eq!(plan["reason"], json!("handoff_incomplete"));

        let prepared =
            continuation_plan(&ready, &json!({ "phase": "prepared", "attempts": 5 }), now).unwrap();
        assert_eq!(prepared["reason"], json!("continuation_outcome_unknown"));
        for state in [
            json!({ "attempts": "1" }),
            json!({ "attempts": true }),
            json!({ "attempts": -1 }),
            json!({ "attempts": 1.5 }),
            json!({ "attempts": null }),
            json!({ "resumed_at": "not-a-date" }),
        ] {
            let plan = continuation_plan(&ready, &state, now).unwrap();
            assert_eq!(
                plan["reason"],
                json!("continuation_state_invalid"),
                "{state}"
            );
            assert_eq!(plan["action"], json!("attention_required"));
        }
        for state in [json!({ "attempts": 2 }), json!({ "attempts": 3 })] {
            assert_eq!(
                continuation_plan(&ready, &state, now).unwrap()["reason"],
                json!("continuation_budget_exhausted")
            );
        }
    }

    #[test]
    fn cooldown_boundary_excludes_exactly_the_window() {
        let ready = snapshot("handoff_incomplete", json!("2026-01-01T00:00:00Z"));
        let resumed = "2026-01-02T00:00:00Z";
        let now = parse_stamp("2026-01-02T06:00:00Z").unwrap();
        let plan = continuation_plan(&ready, &json!({ "resumed_at": resumed }), now).unwrap();
        assert_eq!(plan["action"], json!("resume_existing_repair"));
        let inside = stamp_at(now.micros() - 1);
        assert_eq!(
            continuation_plan(&ready, &json!({ "resumed_at": resumed }), inside).unwrap()["reason"],
            json!("continuation_cooldown")
        );
    }

    #[test]
    fn continuation_plan_verifies_the_native_run() {
        let now = stamp_at(parse_stamp("2026-01-02T00:00:00Z").unwrap().micros());
        for run in [
            run("running", json!("2026-01-01T00:00:00Z"), UUID_A),
            run("completed", json!("2026-01-01T00:00:00"), UUID_A),
            run("completed", json!("2026-01-01T00:00:00Z"), "nope"),
        ] {
            let snap = json!({
                "source": { "identifier": "SYN-SOURCE" },
                "child": { "identifier": "SYN-REPAIR" },
                "reason": "handoff_incomplete",
                "run": run,
            });
            assert_eq!(
                continuation_plan(&snap, &json!({}), now).unwrap()["reason"],
                json!("continuation_native_run_unverified")
            );
        }
    }

    fn issue(identifier: &str, status: &str, metadata: Value) -> Value {
        json!({
            "identifier": identifier,
            "status": status,
            "metadata": metadata,
            "assignee_type": "agent",
        })
    }

    fn journal(entries: &[(&str, &str)]) -> Vec<JournalFile> {
        entries
            .iter()
            .map(|(stem, text)| JournalFile {
                stem: (*stem).to_owned(),
                text: (*text).to_owned(),
            })
            .collect()
    }

    #[test]
    fn recovery_health_reports_starvation_and_attention() {
        let issues = [issue(
            "SYN-1",
            "in_review",
            json!({ "delivery_repair_count": 2, "work_owner": "ai" }),
        )];
        let health = recovery_health(&issues, &[]).unwrap();
        assert_eq!(health["source_count"], json!(1));
        assert_eq!(
            health["findings"][0]["code"],
            json!("repair_queue_supply_starved")
        );

        let supplied = [
            issue(
                "SYN-1",
                "in_review",
                json!({ "delivery_repair_count": 2, "work_owner": "ai" }),
            ),
            issue("SYN-2", "todo", json!({ "work_owner": "ai" })),
        ];
        assert_eq!(
            recovery_health(&supplied, &[]).unwrap()["findings"],
            json!([])
        );

        let files = journal(&[(
            "latest",
            r#"{"attention_required":[{"source":"S","child":"C","reason":"continuation_cooldown"},{"source":"S","child":"C","reason":"continuation_admission_full"},{"source":"S2","child":"C2","reason":"handoff_incomplete"}]}"#,
        )]);
        let health = recovery_health(&supplied, &files).unwrap();
        let finding = &health["findings"][0];
        assert_eq!(
            finding["code"],
            json!("repair_continuation_needs_attention")
        );
        assert_eq!(finding["count"], json!(1));
        assert_eq!(finding["detail"][0]["reason"], json!("handoff_incomplete"));
    }

    #[test]
    fn recovery_health_folds_the_journal_and_fails_closed() {
        let files = journal(&[
            ("cursor", r#"{"offset":2}"#),
            ("SYN-key", r#"{"phase":"prepared","source_key":"SYN-1"}"#),
            ("other", r#"{"phase":"queued","source_key":"SYN-2"}"#),
            ("plain", r#"{"phase":"prepared"}"#),
        ]);
        let health = recovery_health(&[], &files).unwrap();
        assert_eq!(health["pending_unknown"], json!(2));
        assert_eq!(health["findings"][0]["detail"], json!(["SYN-1", "plain"]));
        let broken = journal(&[("SYN-key", "{not json")]);
        let health = recovery_health(&[], &broken).unwrap();
        assert_eq!(
            health["findings"][0]["code"],
            json!("repair_continuation_inventory_unknown")
        );
        let broken_latest = journal(&[("latest", "[]")]);
        let health = recovery_health(&[], &broken_latest).unwrap();
        assert_eq!(
            health["findings"][0]["code"],
            json!("repair_continuation_inventory_unknown")
        );
    }

    #[test]
    fn recovery_health_skips_protected_and_dedupe_rows() {
        let issues = [
            issue(
                "SYN-1",
                "in_review",
                json!({ "delivery_repair_count": 1, "work_owner": "member" }),
            ),
            issue(
                "SYN-2",
                "in_review",
                json!({ "delivery_repair_count": 1, "work_owner": "ai", "dedupe_key": "managed-review-fix:SYN-9" }),
            ),
            issue(
                "SYN-3",
                "in_review",
                json!({ "delivery_repair_count": "0", "work_owner": "ai" }),
            ),
            issue(
                "SYN-4",
                "in_review",
                json!({ "delivery_repair_count": 1, "work_owner": "ai", "release_allowed": "true" }),
            ),
        ];
        let health = recovery_health(&issues, &[]).unwrap();
        // Python reads the text "0" as a truthy count, so SYN-3 stays a source.
        assert_eq!(health["source_count"], json!(1));
    }

    #[test]
    fn metadata_decodes_text_values_like_python() {
        let issue = json!({
            "issue": { "metadata": { "count": " 2 ", "flag": "true", "list": "[1, 2]", "quoted": "\"x\"", "blank": "  " } },
        });
        assert_eq!(metadata(&issue, "count", Value::Null), json!(" 2 "));
        assert_eq!(metadata(&issue, "flag", Value::Null), json!(true));
        assert_eq!(metadata(&issue, "list", Value::Null), json!([1, 2]));
        assert_eq!(metadata(&issue, "quoted", Value::Null), json!("x"));
        assert_eq!(metadata(&issue, "blank", Value::Null), json!(""));
        assert_eq!(metadata(&issue, "missing", json!(7)), json!(7));
        assert_eq!(
            safety_reason(&json!({ "metadata": {} })),
            Some("not_ai_owned".to_owned())
        );
    }

    #[test]
    fn malformed_requests_are_invalid() {
        for request in [
            Value::Null,
            json!({}),
            json!({ "op": "nope" }),
            json!({ "op": "canonical_body" }),
            json!({ "op": "latest_completed", "rows": 1 }),
            json!({ "op": "continuation_plan", "snapshot": {} }),
            json!({ "op": "recovery_health", "issues": [], "journal": {} }),
        ] {
            let error = handle_request(request.clone()).expect_err("request must be rejected");
            assert_eq!(
                error.kind,
                agentmesh_ops_kit::ErrorKind::InvalidRequest,
                "{request}"
            );
        }
        let error = handle_request(json!({ "op": "latest_completed", "rows": [run("running", json!("2026-01-01T00:00:00Z"), UUID_A)] }))
            .expect_err("source ValueError");
        assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::Failed);
        assert_eq!(error.message, "worker_history_not_completed");
    }

    #[test]
    fn uuid_pattern_is_lowercase_hex_only() {
        assert!(is_uuid(UUID_A));
        assert!(!is_uuid("01A22FB7-7746-78D5-9D50-492EB7343794"));
        assert!(!is_uuid("01a22fb7774678d59d50492eb7343794"));
        assert!(!is_uuid(""));
    }

    #[test]
    fn journal_files_parse_the_entries() {
        let files = journal_files(Some(&json!({
            "entries": [{ "stem": "latest", "text": "{}" }],
        })))
        .unwrap();
        assert_eq!(files, journal(&[("latest", "{}")]));
        assert!(journal_files(Some(&json!({ "entries": [{ "stem": "x" }] }))).is_err());
    }
}
