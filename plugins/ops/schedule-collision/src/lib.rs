//! Port of the deterministic core of `schedule_collision_common.py`.
//!
//! The crate receives the already-loaded Autopilot rows and agent-name map as
//! request fields; every Multica CLI call (`load_agent_name_map`,
//! `load_live_inventory`, `resolve_multica_bin`) stays in the vault wrapper.
//! A request is `{"op": "<name>", ...fields}`; field names follow the Python
//! argument names so the shadow comparison is a plain JSON comparison.
//!
//! Timestamps are ISO strings. They are normalized to JST (`UTC+09:00`) inline;
//! `timezone` defaults to `Asia/Tokyo`, the only zone Python supports in v1.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

pub const VALVE_TICK_MINUTES: i64 = 30;
pub const SAME_RUNTIME_CONCURRENCY_LIMIT: i64 = 1;
const TOKYO: &str = "Asia/Tokyo";
const ACTIVE_AUTOPILOT_RUN_STATUSES: [&str; 4] = ["running", "queued", "in_progress", "pending"];
const ACTIVE_ISSUE_RUN_STATUSES: [&str; 2] = ["running", "in_progress"];
const QUEUED_ISSUE_RUN_STATUSES: [&str; 1] = ["queued"];
const CONTROLLER_TITLE_BY_KEY: [(&str, &str); 2] = [
    ("backlog-promoter", "Schedule - Backlog Promoter"),
    ("todo-runner", "Schedule - Todo Runner"),
];

const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_MINUTE: i64 = 60 * MICROS_PER_SECOND;
const MICROS_PER_DAY: i64 = 86_400 * MICROS_PER_SECOND;
const JST_OFFSET_MICROS: i64 = 9 * 3_600 * MICROS_PER_SECOND;

type Row = Map<String, Value>;

// ---------------------------------------------------------------------------
// Python-compatible helpers
// ---------------------------------------------------------------------------

/// Characters `str.split()` and `str.strip()` treat as whitespace.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// `repr()` of a string, as used in the `{part!r}` error messages.
fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c != ' ' && (c.is_control() || c.is_whitespace()) => {
                let code = c as u32;
                if code < 0x100 {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x1_0000 {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn truthy(value: Option<&Value>) -> bool {
    value.is_some_and(py_truthy)
}

/// `str(value)` for the scalar shapes Multica rows carry.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `str(value or "")`.
fn str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if py_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

fn get_cloned(row: &Row, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

/// `row[key]` as a string; a missing key is Python's `KeyError`.
fn row_str(row: &Row, key: &str) -> Result<String, OpsError> {
    match row.get(key) {
        None => Err(OpsError::failed(format!("'{key}'"))),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "row field {key} must be a string"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Date and time (UTC micros, JST rendering)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Day {
    year: i64,
    month: i64,
    day: i64,
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        _ => 28,
    }
}

fn valid_day(year: i64, month: i64, day: i64) -> bool {
    (1..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day)
}

impl Day {
    /// Monday is 0, as in Python's `date.weekday()`.
    fn weekday(self) -> i64 {
        (days_from_civil(self.year, self.month, self.day) + 3).rem_euclid(7)
    }

    fn isoformat(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Instant of `hour:minute` JST on this day, in UTC micros.
    fn at_jst(self, hour: i64, minute: i64) -> i64 {
        days_from_civil(self.year, self.month, self.day) * MICROS_PER_DAY
            + (hour * 60 + minute) * MICROS_PER_MINUTE
            - JST_OFFSET_MICROS
    }
}

fn parse_digits(text: &[char]) -> Option<i64> {
    if text.is_empty() || !text.iter().all(char::is_ascii_digit) {
        return None;
    }
    text.iter()
        .try_fold(0_i64, |acc, c| Some(acc * 10 + i64::from(c.to_digit(10)?)))
}

/// `date.fromisoformat` for `YYYY-MM-DD` and `YYYYMMDD`.
fn parse_day(text: &str) -> Result<Day, OpsError> {
    let chars: Vec<char> = text.chars().collect();
    let parts = match chars.len() {
        10 if chars[4] == '-' && chars[7] == '-' => (&chars[0..4], &chars[5..7], &chars[8..10]),
        8 => (&chars[0..4], &chars[4..6], &chars[6..8]),
        _ => return Err(bad_day(text)),
    };
    match (
        parse_digits(parts.0),
        parse_digits(parts.1),
        parse_digits(parts.2),
    ) {
        (Some(year), Some(month), Some(day)) if valid_day(year, month, day) => {
            Ok(Day { year, month, day })
        }
        _ => Err(bad_day(text)),
    }
}

fn bad_day(text: &str) -> OpsError {
    OpsError::invalid_request(format!("day must be an ISO date: {}", py_repr(text)))
}

struct Local {
    day: Day,
    hour: i64,
    minute: i64,
    second: i64,
    micro: i64,
}

fn local_fields(micros: i64) -> Local {
    let local = micros + JST_OFFSET_MICROS;
    let days = local.div_euclid(MICROS_PER_DAY);
    let rest = local.rem_euclid(MICROS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    Local {
        day: Day { year, month, day },
        hour: rest / (3_600 * MICROS_PER_SECOND),
        minute: rest / MICROS_PER_MINUTE % 60,
        second: rest / MICROS_PER_SECOND % 60,
        micro: rest % MICROS_PER_SECOND,
    }
}

/// `datetime.isoformat()` of a JST datetime.
fn iso_jst(micros: i64) -> String {
    let local = local_fields(micros);
    let mut out = format!(
        "{}T{:02}:{:02}:{:02}",
        local.day.isoformat(),
        local.hour,
        local.minute,
        local.second
    );
    if local.micro != 0 {
        out.push_str(&format!(".{:06}", local.micro));
    }
    out.push_str("+09:00");
    out
}

/// `parse_dt`: an ISO timestamp as UTC micros, or `None` when unreadable.
///
/// Reads `YYYY-MM-DD` or `YYYYMMDD`, an optional one-character separator and
/// `HH[:MM[:SS[.f]]]` (or the compact form), then `Z` or `±HH[[:]MM[[:]SS]]`.
/// A timestamp without an offset is read as JST, the owner's machine zone.
fn parse_dt(value: &str) -> Option<i64> {
    if value.is_empty() {
        return None;
    }
    let chars: Vec<char> = value.replace('Z', "+00:00").chars().collect();
    let (year, month, day, mut pos) = if chars.len() >= 10 && chars.get(4) == Some(&'-') {
        if chars[7] != '-' {
            return None;
        }
        (
            parse_digits(&chars[0..4])?,
            parse_digits(&chars[5..7])?,
            parse_digits(&chars[8..10])?,
            10,
        )
    } else if chars.len() >= 8 {
        (
            parse_digits(&chars[0..4])?,
            parse_digits(&chars[4..6])?,
            parse_digits(&chars[6..8])?,
            8,
        )
    } else {
        return None;
    };
    if !valid_day(year, month, day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if pos == chars.len() {
        return Some(days * MICROS_PER_DAY - JST_OFFSET_MICROS);
    }
    pos += 1; // the separator may be any single character
    let rest = &chars[pos..];
    let sign_at = rest.iter().position(|c| *c == '+' || *c == '-');
    let (clock, offset) = match sign_at {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    let (hour, minute, second, micro) = parse_clock(clock)?;
    let mut local =
        days * MICROS_PER_DAY + (hour * 3_600 + minute * 60 + second) * MICROS_PER_SECOND + micro;
    if hour == 24 && (minute, second, micro) != (0, 0, 0) {
        return None;
    }
    if hour > 24 {
        return None;
    }
    let offset_micros = match offset {
        Some(offset) => parse_offset(offset)?,
        None => JST_OFFSET_MICROS,
    };
    local -= offset_micros;
    Some(local)
}

/// `(hour, minute, second, micro)`; hour 24 is accepted for midnight.
fn parse_clock(clock: &[char]) -> Option<(i64, i64, i64, i64)> {
    let (clock, fraction) = match clock.iter().position(|c| *c == '.' || *c == ',') {
        Some(index) => (&clock[..index], Some(&clock[index + 1..])),
        None => (clock, None),
    };
    let micro = match fraction {
        None => 0,
        Some(digits) => {
            parse_digits(digits)?;
            let mut padded: Vec<char> = digits.iter().take(6).copied().collect();
            padded.resize(6, '0');
            parse_digits(&padded)?
        }
    };
    let (hour, minute, second) = if clock.contains(&':') {
        let parts: Vec<&[char]> = clock.split(|c| *c == ':').collect();
        if parts.iter().any(|part| part.len() != 2) || parts.len() > 3 {
            return None;
        }
        (
            parse_digits(parts[0])?,
            parts.get(1).map_or(Some(0), |part| parse_digits(part))?,
            parts.get(2).map_or(Some(0), |part| parse_digits(part))?,
        )
    } else {
        match clock.len() {
            2 => (parse_digits(clock)?, 0, 0),
            4 => (parse_digits(&clock[0..2])?, parse_digits(&clock[2..4])?, 0),
            6 => (
                parse_digits(&clock[0..2])?,
                parse_digits(&clock[2..4])?,
                parse_digits(&clock[4..6])?,
            ),
            _ => return None,
        }
    };
    if hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    if fraction.is_some() && clock.len() < 2 {
        return None;
    }
    Some((hour, minute, second, micro))
}

fn parse_offset(offset: &[char]) -> Option<i64> {
    let sign = if offset[0] == '-' { -1 } else { 1 };
    let body = &offset[1..];
    let (hour, minute, second) = if body.contains(&':') {
        let parts: Vec<&[char]> = body.split(|c| *c == ':').collect();
        if parts.iter().any(|part| part.len() != 2) || parts.len() > 3 {
            return None;
        }
        (
            parse_digits(parts[0])?,
            parts.get(1).map_or(Some(0), |part| parse_digits(part))?,
            parts.get(2).map_or(Some(0), |part| parse_digits(part))?,
        )
    } else {
        match body.len() {
            2 => (parse_digits(body)?, 0, 0),
            4 => (parse_digits(&body[0..2])?, parse_digits(&body[2..4])?, 0),
            6 => (
                parse_digits(&body[0..2])?,
                parse_digits(&body[2..4])?,
                parse_digits(&body[4..6])?,
            ),
            _ => return None,
        }
    };
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(sign * (hour * 3_600 + minute * 60 + second) * MICROS_PER_SECOND)
}

fn valve_tick_start(micros: i64, tick_minutes: i64) -> i64 {
    let local = micros + JST_OFFSET_MICROS;
    let minute_start = local.div_euclid(MICROS_PER_MINUTE) * MICROS_PER_MINUTE;
    let minute = (minute_start / MICROS_PER_MINUTE).rem_euclid(60);
    let floored = minute / tick_minutes * tick_minutes;
    minute_start - (minute - floored) * MICROS_PER_MINUTE - JST_OFFSET_MICROS
}

fn same_valve_tick(left: i64, right: i64, tick_minutes: i64) -> bool {
    valve_tick_start(left, tick_minutes) == valve_tick_start(right, tick_minutes)
}

// ---------------------------------------------------------------------------
// Controller title and runtime lane
// ---------------------------------------------------------------------------

fn controller_title(key: &str) -> Option<&'static str> {
    CONTROLLER_TITLE_BY_KEY
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, title)| *title)
}

pub fn controller_key_for_title(title: &str) -> Option<&'static str> {
    if let Some((key, _)) = CONTROLLER_TITLE_BY_KEY
        .iter()
        .find(|(_, candidate)| *candidate == title)
    {
        return Some(key);
    }
    let lowered = title.to_lowercase();
    if lowered.contains("backlog promoter") {
        return Some("backlog-promoter");
    }
    if lowered.contains("todo runner") {
        return Some("todo-runner");
    }
    None
}

pub fn normalize_runtime_lane(agent_name: Option<&str>) -> String {
    let text = match agent_name {
        Some(name) if !name.is_empty() => py_strip(name).to_lowercase(),
        _ => "unknown".to_owned(),
    };
    for (needle, lane) in [
        ("spark router", "spark-router"),
        ("spark scout", "spark-scout"),
        ("ace", "pi-ace"),
        ("glm", "pi-glm"),
        ("codex", "codex"),
    ] {
        if text.contains(needle) {
            return lane.to_owned();
        }
    }
    let mut slug = String::new();
    let mut separator_pending = false;
    for c in text.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            separator_pending = false;
            slug.push(c);
        } else {
            separator_pending = true;
        }
    }
    if slug.is_empty() {
        "unknown".to_owned()
    } else {
        slug
    }
}

// ---------------------------------------------------------------------------
// Cron
// ---------------------------------------------------------------------------

fn ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn saturating_number(text: &str) -> i64 {
    text.parse::<i64>().unwrap_or(i64::MAX)
}

fn expand_part(part: &str, minimum: i64, maximum: i64) -> Result<Vec<i64>, OpsError> {
    let part = py_strip(part);
    if part.contains(',') {
        let mut out = Vec::new();
        for item in part.split(',') {
            out.extend(expand_part(item, minimum, maximum)?);
        }
        out.sort_unstable();
        out.dedup();
        return Ok(out);
    }
    let invalid = || OpsError::failed(format!("invalid cron field: {}", py_repr(part)));
    let (base, step_text) = match part.split_once('/') {
        Some((base, step)) if ascii_digits(step) => (base, Some(step)),
        Some(_) => return Err(invalid()),
        None => (part, None),
    };
    let range = match base.split_once('-') {
        Some((low, high)) if ascii_digits(low) && ascii_digits(high) => Some((low, high)),
        Some(_) => return Err(invalid()),
        None => None,
    };
    if base != "*" && range.is_none() && !ascii_digits(base) {
        return Err(invalid());
    }
    let step = step_text.map_or(1, saturating_number);
    if step < 1 {
        return Err(OpsError::failed("cron step must be positive"));
    }
    let (start, end) = if base == "*" {
        (minimum, maximum)
    } else if let Some((low, high)) = range {
        (saturating_number(low), saturating_number(high))
    } else {
        let start = saturating_number(base);
        (start, if step_text.is_some() { maximum } else { start })
    };
    if !(minimum <= start && start <= end && end <= maximum) {
        return Err(OpsError::failed(format!(
            "cron field out of range {minimum}..{maximum}: {}",
            py_repr(part)
        )));
    }
    let mut values = Vec::new();
    let mut current = start;
    while current <= end {
        values.push(current);
        match current.checked_add(step) {
            Some(next) => current = next,
            None => break,
        }
    }
    Ok(values)
}

fn cron_fields(cron_expression: &str, timezone_name: &str) -> Result<Vec<String>, OpsError> {
    let mut fields: Vec<&str> = cron_expression
        .split(is_py_space)
        .filter(|field| !field.is_empty())
        .collect();
    if fields
        .first()
        .is_some_and(|field| field.starts_with("TZ=") || field.starts_with("CRON_TZ="))
    {
        let prefix = fields.remove(0);
        let prefix_zone = prefix.split_once('=').map_or("", |(_, zone)| zone);
        if prefix_zone != timezone_name {
            return Err(OpsError::failed(
                "cron timezone prefix conflicts with trigger timezone",
            ));
        }
    }
    if timezone_name != TOKYO {
        return Err(OpsError::failed(
            "only Asia/Tokyo normalization is supported in v1",
        ));
    }
    if fields.len() != 5 {
        return Err(OpsError::failed(
            "cron requires exactly five fields after optional timezone prefix",
        ));
    }
    for (field, (minimum, maximum)) in
        fields
            .iter()
            .zip([(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)])
    {
        expand_part(field, minimum, maximum)?;
    }
    Ok(fields.into_iter().map(str::to_owned).collect())
}

fn cron_matches_day(cron_expression: &str, day: Day) -> Result<bool, OpsError> {
    let fields = cron_fields(cron_expression, TOKYO)?;
    let (dom_field, month_field, dow_field) = (&fields[2], &fields[3], &fields[4]);
    if !expand_part(month_field, 1, 12)?.contains(&day.month) {
        return Ok(false);
    }
    let dom_values = expand_part(dom_field, 1, 31)?;
    let dow_values = expand_part(dow_field, 0, 7)?;
    // cron weekday: 0 or 7 = Sunday
    let weekday = (day.weekday() + 1) % 7;
    let dom_match = dom_values.contains(&day.day);
    let dow_match = dow_values.contains(&weekday) || (weekday == 0 && dow_values.contains(&7));
    if dom_field != "*" && dow_field != "*" {
        return Ok(dom_match || dow_match);
    }
    if dom_field != "*" {
        return Ok(dom_match);
    }
    if dow_field != "*" {
        return Ok(dow_match);
    }
    Ok(true)
}

fn expand_cron_fire_times(
    cron_expression: &str,
    day: Day,
    timezone_name: &str,
) -> Result<Vec<i64>, OpsError> {
    let fields = cron_fields(cron_expression, timezone_name)?;
    if !cron_matches_day(cron_expression, day)? {
        return Ok(Vec::new());
    }
    let minutes = expand_part(&fields[0], 0, 59)?;
    let hours = expand_part(&fields[1], 0, 23)?;
    let mut fires = Vec::new();
    for hour in &hours {
        for minute in &minutes {
            fires.push(day.at_jst(*hour, *minute));
        }
    }
    fires.sort_unstable();
    Ok(fires)
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

fn flatten_autopilot_inventory(
    autopilots: &[Value],
    names: &Map<String, Value>,
    include_paused: bool,
) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for autopilot in autopilots {
        let Some(autopilot) = autopilot.as_object() else {
            continue;
        };
        let status = str_or_empty(autopilot.get("status"));
        if status != "active" && !(include_paused && status == "paused") {
            continue;
        }
        let assignee_id = str_or_empty(autopilot.get("assignee_id"));
        let agent_name = match names.get(&assignee_id) {
            Some(name) => py_str(name),
            None if assignee_id.is_empty() => "unknown".to_owned(),
            None => assignee_id.clone(),
        };
        let runtime_lane = normalize_runtime_lane(Some(&agent_name));
        let title = str_or_empty(autopilot.get("title"));
        let controller_key = controller_key_for_title(&title);
        let mut triggers: Vec<Value> = match autopilot.get("triggers") {
            Some(Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        if triggers.is_empty() && truthy(autopilot.get("cron_expression")) {
            triggers = vec![json!({
                "id": get_cloned(autopilot, "trigger_id"),
                "enabled": true,
                "cron_expression": get_cloned(autopilot, "cron_expression"),
                "timezone": if truthy(autopilot.get("timezone")) {
                    get_cloned(autopilot, "timezone")
                } else {
                    json!(TOKYO)
                },
                "label": get_cloned(autopilot, "trigger_label"),
            })];
        }
        for trigger in &triggers {
            let Some(trigger) = trigger.as_object() else {
                continue;
            };
            let kind = trigger.get("kind");
            let schedule = kind == Some(&json!("schedule"))
                || (!truthy(kind) && truthy(trigger.get("cron_expression")));
            if !truthy(trigger.get("enabled")) || !schedule {
                continue;
            }
            let next_run_at = match trigger.get("next_run_at") {
                Some(value) if py_truthy(value) => value.clone(),
                _ => get_cloned(autopilot, "next_run_at"),
            };
            let last_run_status = str_or_empty(autopilot.get("last_run_status")).to_lowercase();
            let timezone = str_or_empty(trigger.get("timezone"));
            let mut row = Row::new();
            row.insert(
                "autopilot_id".into(),
                json!(str_or_empty(autopilot.get("id"))),
            );
            row.insert("autopilot_title".into(), json!(title));
            row.insert("autopilot_status".into(), json!(status));
            row.insert("controller_key".into(), json!(controller_key));
            row.insert(
                "controller_class".into(),
                json!(controller_key.is_some() || title.starts_with("Schedule -")),
            );
            row.insert("assignee_id".into(), json!(assignee_id));
            row.insert("agent_name".into(), json!(agent_name));
            row.insert("runtime_lane".into(), json!(runtime_lane));
            row.insert("trigger_id".into(), json!(str_or_empty(trigger.get("id"))));
            row.insert("trigger_label".into(), get_cloned(trigger, "label"));
            row.insert(
                "cron_expression".into(),
                json!(str_or_empty(trigger.get("cron_expression"))),
            );
            row.insert(
                "timezone".into(),
                json!(if timezone.is_empty() {
                    TOKYO.to_owned()
                } else {
                    timezone
                }),
            );
            row.insert("last_run_at".into(), get_cloned(autopilot, "last_run_at"));
            row.insert(
                "last_run_status".into(),
                if last_run_status.is_empty() {
                    Value::Null
                } else {
                    json!(last_run_status)
                },
            );
            row.insert("next_run_at".into(), next_run_at);
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| {
        [
            "runtime_lane",
            "cron_expression",
            "autopilot_title",
            "trigger_id",
        ]
        .map(|key| row.get(key).map(py_str).unwrap_or_default())
    });
    rows
}

fn duplicate_trigger_findings(rows: &[Row]) -> Result<Vec<Value>, OpsError> {
    let mut by_autopilot: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
    for row in rows {
        by_autopilot
            .entry(row_str(row, "autopilot_id")?)
            .or_default()
            .push(row);
    }
    let mut findings = Vec::new();
    for (autopilot_id, group) in by_autopilot {
        if group.len() < 2 {
            continue;
        }
        let mut trigger_ids = Vec::new();
        let mut crons = Vec::new();
        let mut labels = Vec::new();
        for item in &group {
            trigger_ids.push(get_required(item, "trigger_id")?);
            crons.push(get_required(item, "cron_expression")?);
            labels.push(get_cloned(item, "trigger_label"));
        }
        findings.push(json!({
            "autopilot_id": autopilot_id,
            "autopilot_title": get_required(group[0], "autopilot_title")?,
            "enabled_trigger_count": group.len(),
            "trigger_ids": trigger_ids,
            "cron_expressions": crons,
            "labels": labels,
        }));
    }
    Ok(findings)
}

fn get_required(row: &Row, key: &str) -> Result<Value, OpsError> {
    row.get(key)
        .cloned()
        .ok_or_else(|| OpsError::failed(format!("'{key}'")))
}

/// Fire instants of the day with the rows firing at each, in insertion order.
type FireMap = Vec<(i64, Vec<Row>)>;

fn fire_map_for_day(rows: &[Row], day: Day) -> Result<FireMap, OpsError> {
    let mut fire_map: FireMap = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    for row in rows {
        let cron_expression = match row.get("cron_expression") {
            Some(Value::String(text)) => text.as_str(),
            None | Some(Value::Null) => "",
            Some(value) if !py_truthy(value) => "",
            Some(_) => {
                return Err(OpsError::invalid_request(
                    "row field cron_expression must be a string",
                ))
            }
        };
        if cron_expression.is_empty() {
            continue;
        }
        let timezone = match row.get("timezone") {
            Some(Value::String(text)) if !text.is_empty() => text.as_str(),
            Some(Value::String(_)) | None | Some(Value::Null) => TOKYO,
            Some(value) if !py_truthy(value) => TOKYO,
            Some(_) => {
                return Err(OpsError::invalid_request(
                    "row field timezone must be a string",
                ))
            }
        };
        for fire_at in expand_cron_fire_times(cron_expression, day, timezone)? {
            let slot = *index.entry(fire_at).or_insert_with(|| {
                fire_map.push((fire_at, Vec::new()));
                fire_map.len() - 1
            });
            fire_map[slot].1.push(row.clone());
        }
    }
    Ok(fire_map)
}

fn overlapping_controller_windows(
    rows: &[Row],
    day: Day,
    tick_minutes: i64,
) -> Result<Vec<Value>, OpsError> {
    let fire_map = fire_map_for_day(rows, day)?;
    let mut tick_map: BTreeMap<(i64, String), Vec<Row>> = BTreeMap::new();
    for (fire_at, fired_rows) in &fire_map {
        let tick = valve_tick_start(*fire_at, tick_minutes);
        for row in fired_rows {
            if !truthy(row.get("controller_class")) {
                continue;
            }
            let bucket = tick_map
                .entry((tick, row_str(row, "runtime_lane")?))
                .or_default();
            if !bucket.contains(row) {
                bucket.push(row.clone());
            }
        }
    }
    let mut overlaps = Vec::new();
    for ((tick, runtime_lane), group) in &tick_map {
        let mut unique: Vec<(String, &Row)> = Vec::new();
        for row in group {
            let id = row_str(row, "autopilot_id")?;
            match unique.iter_mut().find(|(known, _)| *known == id) {
                Some(slot) => slot.1 = row,
                None => unique.push((id, row)),
            }
        }
        if unique.len() < 2 {
            continue;
        }
        let tick_end = tick + tick_minutes * MICROS_PER_MINUTE;
        let mut fire_times = BTreeSet::new();
        for (fire_at, fired_rows) in &fire_map {
            if !(*tick <= *fire_at && *fire_at < tick_end) {
                continue;
            }
            for row in fired_rows {
                let id = row_str(row, "autopilot_id")?;
                if unique.iter().any(|(known, _)| *known == id) {
                    fire_times.insert(iso_jst(*fire_at));
                }
            }
        }
        let mut titles = BTreeSet::new();
        for (_, row) in &unique {
            titles.insert(row_str(row, "autopilot_title")?);
        }
        overlaps.push(json!({
            "runtime_lane": runtime_lane,
            "valve_tick_start_jst": iso_jst(*tick),
            "controller_count": unique.len(),
            "autopilot_titles": titles,
            "trigger_labels": unique
                .iter()
                .map(|(_, row)| get_cloned(row, "trigger_label"))
                .collect::<Vec<_>>(),
            "fire_times_jst": fire_times,
        }));
    }
    Ok(overlaps)
}

fn build_schedule_collision_report(
    rows: &[Row],
    day: Day,
    tick_minutes: i64,
) -> Result<Value, OpsError> {
    let fire_map = fire_map_for_day(rows, day)?;
    let mut ordered: Vec<&(i64, Vec<Row>)> = fire_map.iter().collect();
    ordered.sort_by_key(|(fire_at, _)| *fire_at);
    let mut schedule_rows: Vec<(String, String, String, Value)> = Vec::new();
    for (fire_at, fired) in ordered {
        for row in fired {
            let entry = json!({
                "fire_at_jst": iso_jst(*fire_at),
                "valve_tick_start_jst": iso_jst(valve_tick_start(*fire_at, tick_minutes)),
                "autopilot_title": get_required(row, "autopilot_title")?,
                "controller_key": get_cloned(row, "controller_key"),
                "runtime_lane": get_required(row, "runtime_lane")?,
                "cron_expression": get_required(row, "cron_expression")?,
                "trigger_label": get_cloned(row, "trigger_label"),
            });
            schedule_rows.push((
                iso_jst(*fire_at),
                row_str(row, "runtime_lane")?,
                row_str(row, "autopilot_title")?,
                entry,
            ));
        }
    }
    schedule_rows
        .sort_by(|left, right| (&left.0, &left.1, &left.2).cmp(&(&right.0, &right.1, &right.2)));
    let overlaps = overlapping_controller_windows(rows, day, tick_minutes)?;
    let duplicates = duplicate_trigger_findings(rows)?;
    let mut autopilots = BTreeSet::new();
    for row in rows {
        autopilots.insert(row_str(row, "autopilot_id")?);
    }
    Ok(json!({
        "schema_version": 1,
        "day_jst": day.isoformat(),
        "timezone": TOKYO,
        "valve_tick_minutes": tick_minutes,
        "same_runtime_concurrency_limit": SAME_RUNTIME_CONCURRENCY_LIMIT,
        "active_trigger_count": rows.len(),
        "active_autopilot_count": autopilots.len(),
        "schedule_rows": schedule_rows.into_iter().map(|item| item.3).collect::<Vec<_>>(),
        "duplicate_triggers": duplicates,
        "overlapping_controller_windows": overlaps,
        "collision_count": overlaps.len(),
    }))
}

// ---------------------------------------------------------------------------
// Run presence and admission
// ---------------------------------------------------------------------------

fn classify_issue_run_presence(
    issue: &Row,
    runs: &[Value],
    now: i64,
    stale_after_micros: i64,
) -> Value {
    let status = str_or_empty(issue.get("status"));
    let run_key = |run: &Row| {
        let started = str_or_empty(run.get("started_at"));
        if started.is_empty() {
            str_or_empty(run.get("created_at"))
        } else {
            started
        }
    };
    let mut ordered: Vec<&Row> = runs.iter().filter_map(Value::as_object).collect();
    // Python sorts with reverse=True, which keeps equal keys in input order.
    ordered.sort_by_key(|run| std::cmp::Reverse(run_key(run)));
    let latest = ordered.first().copied();
    let latest_status = latest
        .map(|run| str_or_empty(run.get("status")).to_lowercase())
        .unwrap_or_default();
    let status_of = |run: &Row| str_or_empty(run.get("status")).to_lowercase();
    let active = ordered
        .iter()
        .filter(|run| ACTIVE_ISSUE_RUN_STATUSES.contains(&status_of(run).as_str()))
        .count();
    let queued = ordered
        .iter()
        .filter(|run| QUEUED_ISSUE_RUN_STATUSES.contains(&status_of(run).as_str()))
        .count();
    let latest_started = latest.and_then(|run| parse_dt(&run_key(run)));
    let mut stale_in_progress = status == "in_progress" && active == 0 && queued == 0;
    let non_terminal = ACTIVE_ISSUE_RUN_STATUSES
        .iter()
        .chain(QUEUED_ISSUE_RUN_STATUSES.iter())
        .any(|candidate| *candidate == latest_status);
    if stale_in_progress
        && latest_started.is_some_and(|started| now - started < stale_after_micros)
        && non_terminal
    {
        stale_in_progress = false;
    }
    json!({
        "issue_status": status,
        "latest_run_status": if latest_status.is_empty() { Value::Null } else { json!(latest_status) },
        "has_active_run": active > 0,
        "has_queued_run": queued > 0,
        "queued_run_count": queued,
        "active_run_count": active,
        "stale_in_progress": stale_in_progress,
        "counts_as_active_work": active > 0 || queued > 0,
    })
}

fn active_runtime_controller_rows(
    rows: &[Row],
    runtime_lane: &Value,
    now: i64,
    tick_minutes: i64,
) -> Vec<Row> {
    let mut active = Vec::new();
    for row in rows {
        if &get_cloned(row, "runtime_lane") != runtime_lane {
            continue;
        }
        if let Some(Value::String(status)) = row.get("last_run_status") {
            if ACTIVE_AUTOPILOT_RUN_STATUSES.contains(&status.as_str()) {
                active.push(row.clone());
                continue;
            }
        }
        let last_run_at = parse_dt(&str_or_empty(row.get("last_run_at")));
        if last_run_at.is_some_and(|last| same_valve_tick(last, now, tick_minutes)) {
            active.push(row.clone());
        }
    }
    active
}

fn sorted_titles(rows: &[&Row]) -> Result<Vec<String>, OpsError> {
    let mut titles = BTreeSet::new();
    for row in rows {
        titles.insert(row_str(row, "autopilot_title")?);
    }
    Ok(titles.into_iter().collect())
}

fn evaluate_controller_admission(
    controller_key: &str,
    rows: &[Row],
    now: i64,
    tick_minutes: i64,
) -> Result<Value, OpsError> {
    let title = controller_title(controller_key);
    let key_value = json!(controller_key);
    let me_rows: Vec<&Row> = rows
        .iter()
        .filter(|row| {
            row.get("controller_key") == Some(&key_value)
                || title.is_some_and(|title| row.get("autopilot_title") == Some(&json!(title)))
        })
        .collect();
    let Some(me) = me_rows.first() else {
        return Ok(json!({
            "admit": true,
            "reason": "controller_not_in_inventory",
            "controller_key": controller_key,
            "warning": "controller row missing from inventory",
        }));
    };
    let runtime_lane = get_required(me, "runtime_lane")?;
    let tick = valve_tick_start(now, tick_minutes);
    let my_id = get_cloned(me, "autopilot_id");
    let other_active: Vec<Row> =
        active_runtime_controller_rows(rows, &runtime_lane, now, tick_minutes)
            .into_iter()
            .filter(|row| {
                get_cloned(row, "controller_key") != key_value
                    && get_cloned(row, "autopilot_id") != my_id
            })
            .collect();
    let today = local_fields(now).day;
    let mut unique_firing: Vec<(String, Row)> = Vec::new();
    for (fire_at, fired) in fire_map_for_day(rows, today)? {
        if !same_valve_tick(fire_at, now, tick_minutes) {
            continue;
        }
        for row in fired {
            if get_cloned(&row, "runtime_lane") != runtime_lane
                || !truthy(row.get("controller_class"))
            {
                continue;
            }
            let id = row_str(&row, "autopilot_id")?;
            match unique_firing.iter_mut().find(|(known, _)| *known == id) {
                Some(slot) => slot.1 = row,
                None => unique_firing.push((id, row)),
            }
        }
    }
    let firing_rows: Vec<&Row> = unique_firing.iter().map(|(_, row)| row).collect();
    let scheduled = sorted_titles(&firing_rows)?;
    if !other_active.is_empty() {
        let active_rows: Vec<&Row> = other_active.iter().collect();
        return Ok(json!({
            "admit": false,
            "reason": "same_runtime_active_controller",
            "controller_key": controller_key,
            "runtime_lane": runtime_lane,
            "valve_tick_start_jst": iso_jst(tick),
            "active_controllers": sorted_titles(&active_rows)?,
            "same_runtime_concurrency_limit": SAME_RUNTIME_CONCURRENCY_LIMIT,
            "scheduled_controllers_in_tick": scheduled,
        }));
    }
    Ok(json!({
        "admit": true,
        "reason": null,
        "controller_key": controller_key,
        "runtime_lane": runtime_lane,
        "valve_tick_start_jst": iso_jst(tick),
        "same_runtime_concurrency_limit": SAME_RUNTIME_CONCURRENCY_LIMIT,
        "scheduled_controllers_in_tick": scheduled,
        "admission_policy": "one_admission_per_valve_tick_when_runtime_active",
    }))
}

// ---------------------------------------------------------------------------
// Request decoding and dispatch
// ---------------------------------------------------------------------------

fn field<'a>(request: &'a Row, name: &str) -> Result<&'a Value, OpsError> {
    request
        .get(name)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} is required")))
}

fn str_field<'a>(request: &'a Row, name: &str) -> Result<&'a str, OpsError> {
    field(request, name)?
        .as_str()
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be a string")))
}

fn rows_field(request: &Row, name: &str) -> Result<Vec<Row>, OpsError> {
    field(request, name)?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an array")))?
        .iter()
        .map(|row| {
            row.as_object()
                .cloned()
                .ok_or_else(|| OpsError::invalid_request(format!("{name} must hold objects")))
        })
        .collect()
}

fn day_field(request: &Row) -> Result<Day, OpsError> {
    parse_day(str_field(request, "day")?)
}

fn time_field(request: &Row, name: &str) -> Result<i64, OpsError> {
    let text = str_field(request, name)?;
    parse_dt(text).ok_or_else(|| {
        OpsError::invalid_request(format!(
            "{name} must be an ISO timestamp: {}",
            py_repr(text)
        ))
    })
}

fn tick_field(request: &Row) -> Result<i64, OpsError> {
    match request.get("tick_minutes") {
        None | Some(Value::Null) => Ok(VALVE_TICK_MINUTES),
        Some(value) => value
            .as_i64()
            .filter(|minutes| *minutes >= 1)
            .ok_or_else(|| OpsError::invalid_request("tick_minutes must be a positive integer")),
    }
}

/// Valve ticks are JST-only in v1; `timezone` defaults to `Asia/Tokyo`.
fn check_timezone(request: &Row) -> Result<(), OpsError> {
    match request.get("timezone") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(zone)) if zone == TOKYO => Ok(()),
        Some(Value::String(_)) => Err(OpsError::failed(
            "only Asia/Tokyo normalization is supported in v1",
        )),
        Some(_) => Err(OpsError::invalid_request("timezone must be a string")),
    }
}

fn rows_value(rows: Vec<Row>) -> Value {
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

/// Handle one request: dispatch on `op`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be an object"));
    };
    match str_field(&request, "op")? {
        "controller_key_for_title" => {
            let title = str_field(&request, "title")?;
            Ok(json!(controller_key_for_title(title)))
        }
        "normalize_runtime_lane" => {
            let name = match request.get("agent_name") {
                None | Some(Value::Null) => None,
                Some(Value::String(name)) => Some(name.as_str()),
                Some(_) => return Err(OpsError::invalid_request("agent_name must be a string")),
            };
            Ok(json!(normalize_runtime_lane(name)))
        }
        "valve_tick_start" => {
            check_timezone(&request)?;
            let start = valve_tick_start(time_field(&request, "dt")?, tick_field(&request)?);
            Ok(json!(iso_jst(start)))
        }
        "same_valve_tick" => {
            check_timezone(&request)?;
            let tick = tick_field(&request)?;
            let left = time_field(&request, "left")?;
            let right = time_field(&request, "right")?;
            Ok(json!(same_valve_tick(left, right, tick)))
        }
        "cron_matches_day" => {
            let cron = str_field(&request, "cron_expression")?;
            Ok(json!(cron_matches_day(cron, day_field(&request)?)?))
        }
        "expand_cron_fire_times" => {
            let cron = str_field(&request, "cron_expression")?;
            let zone = match request.get("timezone") {
                None | Some(Value::Null) => TOKYO,
                Some(Value::String(zone)) => zone.as_str(),
                Some(_) => return Err(OpsError::invalid_request("timezone must be a string")),
            };
            let fires = expand_cron_fire_times(cron, day_field(&request)?, zone)?;
            Ok(json!(fires.into_iter().map(iso_jst).collect::<Vec<_>>()))
        }
        "flatten_autopilot_inventory" => {
            let autopilots = field(&request, "autopilots")?
                .as_array()
                .ok_or_else(|| OpsError::invalid_request("autopilots must be an array"))?;
            let names = match request.get("agent_name_by_id") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(names)) => names.clone(),
                Some(_) => {
                    return Err(OpsError::invalid_request(
                        "agent_name_by_id must be an object",
                    ))
                }
            };
            let include_paused = truthy(request.get("include_paused"));
            Ok(rows_value(flatten_autopilot_inventory(
                autopilots,
                &names,
                include_paused,
            )))
        }
        "duplicate_trigger_findings" => Ok(Value::Array(duplicate_trigger_findings(&rows_field(
            &request, "rows",
        )?)?)),
        "fire_map_for_day" => {
            let rows = rows_field(&request, "rows")?;
            let fire_map = fire_map_for_day(&rows, day_field(&request)?)?;
            Ok(Value::Array(
                fire_map
                    .into_iter()
                    .map(|(fire_at, fired)| {
                        json!({ "fire_at_jst": iso_jst(fire_at), "rows": rows_value(fired) })
                    })
                    .collect(),
            ))
        }
        "overlapping_controller_windows" => {
            let rows = rows_field(&request, "rows")?;
            let day = day_field(&request)?;
            Ok(Value::Array(overlapping_controller_windows(
                &rows,
                day,
                tick_field(&request)?,
            )?))
        }
        "build_schedule_collision_report" => {
            let rows = rows_field(&request, "rows")?;
            let day = day_field(&request)?;
            build_schedule_collision_report(&rows, day, tick_field(&request)?)
        }
        "classify_issue_run_presence" => {
            let issue = field(&request, "issue")?
                .as_object()
                .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
            let runs = field(&request, "runs")?
                .as_array()
                .ok_or_else(|| OpsError::invalid_request("runs must be an array"))?;
            let stale_after = match request.get("stale_after_seconds") {
                None | Some(Value::Null) => 2 * 3_600 * MICROS_PER_SECOND,
                Some(value) => value
                    .as_f64()
                    .map(|seconds| (seconds * 1e6).round() as i64)
                    .ok_or_else(|| {
                        OpsError::invalid_request("stale_after_seconds must be a number")
                    })?,
            };
            Ok(classify_issue_run_presence(
                issue,
                runs,
                time_field(&request, "now")?,
                stale_after,
            ))
        }
        "active_runtime_controller_rows" => {
            let rows = rows_field(&request, "rows")?;
            let lane = field(&request, "runtime_lane")?;
            let now = time_field(&request, "now")?;
            Ok(rows_value(active_runtime_controller_rows(
                &rows,
                lane,
                now,
                tick_field(&request)?,
            )))
        }
        "evaluate_controller_admission" => {
            let rows = rows_field(&request, "rows")?;
            let key = str_field(&request, "controller_key")?;
            let now = time_field(&request, "now")?;
            evaluate_controller_admission(key, &rows, now, tick_field(&request)?)
        }
        other => Err(OpsError::invalid_request(format!(
            "unknown op: {}",
            py_repr(other)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(request: Value) -> Result<Value, OpsError> {
        handle(request)
    }

    #[test]
    fn rejects_unknown_ops_and_non_objects() {
        assert_eq!(
            call(json!({"op": "nope"})).unwrap_err().to_json()["error"]["kind"],
            "invalid_request"
        );
        assert!(call(json!([1])).is_err());
        assert!(call(json!({})).is_err());
    }

    #[test]
    fn calendar_arithmetic_round_trips() {
        for days in [-1_000_000, -1, 0, 1, 20_000, 2_000_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        // 2026-07-11 is a Saturday.
        assert_eq!(parse_day("2026-07-11").unwrap().weekday(), 5);
        assert!(parse_day("2026-02-31").is_err());
        assert!(parse_day("2024-02-29").is_ok());
    }

    #[test]
    fn day_and_timestamp_errors_are_invalid_requests() {
        let err = call(
            json!({"op": "cron_matches_day", "cron_expression": "* * * * *", "day": "2026-02-31"}),
        )
        .unwrap_err();
        assert_eq!(err.to_json()["error"]["kind"], "invalid_request");
        let err = call(json!({"op": "valve_tick_start", "dt": "later"})).unwrap_err();
        assert_eq!(err.to_json()["error"]["kind"], "invalid_request");
    }

    #[test]
    fn non_tokyo_valve_zone_is_rejected_like_cron() {
        let err = call(
            json!({"op": "valve_tick_start", "dt": "2026-07-11T08:03:00+09:00", "timezone": "UTC"}),
        )
        .unwrap_err();
        assert_eq!(
            err.message,
            "only Asia/Tokyo normalization is supported in v1"
        );
    }

    #[test]
    fn timestamps_normalize_to_jst() {
        let start = |dt: &str| {
            call(json!({"op": "valve_tick_start", "dt": dt}))
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(start("2026-07-10T23:45:10Z"), "2026-07-11T08:30:00+09:00");
        assert_eq!(start("20260711T080301+0900"), "2026-07-11T08:00:00+09:00");
        assert_eq!(
            start("2026-07-11T24:00:00+09:00"),
            "2026-07-12T00:00:00+09:00"
        );
        assert_eq!(parse_dt("2026-07-11T08:03:60Z"), None);
        assert_eq!(parse_dt("2026-07-11T08:03:00+24:00"), None);
        assert_eq!(parse_dt(""), None);
    }

    #[test]
    fn python_repr_matches_quote_rules() {
        assert_eq!(py_repr("a"), "'a'");
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("a\tb\\"), "'a\\tb\\\\'");
    }
}
