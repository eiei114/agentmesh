//! Log-aware agent session and cost attribution (unstable).
//!
//! This crate ports one deterministic group from
//! `log_aware_token_efficiency_common.py`: `attribute_sessions_to_agent_tasks`,
//! `normalize_path` as the session-to-task join uses it, and the cost helpers it
//! calls (`known_cost_usd`, `summarize_costs`). Document totals, per-agent rows,
//! row order, ratio rounding and the compact unmatched-session shape match
//! Python. Python remains authoritative until a separate owner decision
//! switches a controller.
//!
//! Multica task collection (`collect_multica_agent_tasks`,
//! `collect_multica_issue_task_attribution`, the task-attribution sidecar cache)
//! and session-file reads stay outside the crate: a request carries the session
//! records and the compact task records the vault wrapper already built, so the
//! library and the stdio binary are pure.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// Message for a request the port cannot interpret, as in the other ports.
const MALFORMED: &str = "malformed input value";

/// `row.get(key)` returns this for an absent key, like Python's `None`.
const NULL: Value = Value::Null;

/// `top_n` default of `attribute_sessions_to_agent_tasks`.
const DEFAULT_TOP_N: i64 = 10;

/// Handle one request document and return the Python-shaped result.
///
/// Every request is an object with an `op` string; the operation table is in
/// the crate `README.md`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "attribute_sessions_to_agent_tasks" => attribute_request(object),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn attribute_request(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let session_records = object_rows(object, "session_records")?;
    let task_records = object_rows(object, "task_records")?;
    let top_n = match object.get("top_n") {
        None | Some(Value::Null) => DEFAULT_TOP_N,
        Some(Value::Number(number)) => number
            .as_i64()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?,
        Some(_) => return Err(OpsError::invalid_request(MALFORMED)),
    };
    attribute_sessions_to_agent_tasks(&session_records, &task_records, top_n)
}

// ---------------------------------------------------------------- request shapes

fn object_rows(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Vec<Map<String, Value>>, OpsError> {
    let items = object
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array")))?;
    items
        .iter()
        .map(|item| {
            item.as_object()
                .cloned()
                .ok_or_else(|| OpsError::invalid_request(MALFORMED))
        })
        .collect()
}

/// `row.get(key)`, with an absent key behaving like a JSON null.
fn field<'a>(row: &'a Map<String, Value>, key: &str) -> &'a Value {
    row.get(key).unwrap_or(&NULL)
}

// ---------------------------------------------------------------- Python scalars

/// Python truthiness for a JSON value.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Python `str(value)` for the scalars a session or task record can carry.
fn python_text(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(flag) => Ok(if *flag { "True" } else { "False" }.to_owned()),
        Value::Null => Ok("None".to_owned()),
        Value::Number(number) => Ok(number_text(number)),
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

fn number_text(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        value.to_string()
    } else if let Some(value) = number.as_u64() {
        value.to_string()
    } else {
        number
            .as_f64()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }
}

/// Python `int(value or 0)` for the counters.
fn python_int(value: Option<&Value>) -> Result<i128, OpsError> {
    let Some(value) = value else {
        return Ok(0);
    };
    if !is_truthy(value) {
        return Ok(0);
    }
    match value {
        Value::Null => Ok(0),
        Value::Bool(flag) => Ok(i128::from(u8::from(*flag))),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(i128::from(value))
            } else if let Some(value) = number.as_u64() {
                Ok(i128::from(value))
            } else if let Some(value) = number.as_f64() {
                if value.is_finite() {
                    Ok(value.trunc() as i128)
                } else {
                    Err(OpsError::invalid_request(MALFORMED))
                }
            } else {
                Err(OpsError::invalid_request(MALFORMED))
            }
        }
        Value::String(text) => {
            parse_int_text(text).ok_or_else(|| OpsError::invalid_request(MALFORMED))
        }
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

/// Python `int(text)`: surrounding ASCII whitespace, an optional sign, digits,
/// and single underscores between digits. Anything else is rejected.
fn parse_int_text(text: &str) -> Option<i128> {
    let trimmed = text.trim_matches(|character: char| character.is_ascii_whitespace());
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_underscore = false;
    for (index, character) in digits.char_indices() {
        if character == '_' {
            if index == 0 || previous_underscore {
                return None;
            }
            previous_underscore = true;
            continue;
        }
        if !character.is_ascii_digit() {
            return None;
        }
        previous_underscore = false;
        value = value
            .checked_mul(10)?
            .checked_add(i128::from(character as u8 - b'0'))?;
    }
    if previous_underscore {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// Python `float(value or 0.0)` for a ranking key.
fn python_float(value: &Value) -> Result<f64, OpsError> {
    if !is_truthy(value) {
        return Ok(0.0);
    }
    match value {
        Value::Null => Ok(0.0),
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| OpsError::invalid_request(MALFORMED)),
        Value::String(text) => text
            .trim_matches(|character: char| character.is_ascii_whitespace())
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| OpsError::invalid_request(MALFORMED)),
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

fn float_value(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn int_value(value: i128) -> Result<Value, OpsError> {
    i64::try_from(value)
        .map(|value| json!(value))
        .map_err(|_| OpsError::failed("integer out of range"))
}

/// Python `round(value, digits)`: correctly rounded on the binary value, ties
/// to even.
fn round_to(value: f64, digits: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.digits$}").parse().unwrap_or(value)
}

/// Python `round(value)` with no digits: an integer, ties to even.
fn round_int(value: f64) -> i128 {
    if !value.is_finite() {
        return 0;
    }
    value.round_ties_even() as i128
}

// ---------------------------------------------------------------- paths

/// Python `normalize_path` for string input: separators become `/`, repeated
/// separators and `.` segments collapse, a trailing separator is dropped, and
/// the result is lowercased. An empty or missing value gives `""`.
///
/// `~` is not expanded because the crate reads no environment.
pub fn normalize_path(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let unified = value.replace('\\', "/");
    let rooted = unified.starts_with('/');
    let segments: Vec<&str> = unified
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let mut joined = segments.join("/");
    if rooted {
        joined.insert(0, '/');
    }
    if joined.is_empty() {
        joined.push('.');
    }
    joined.to_lowercase()
}

/// `normalize_path(row.get("session_file"))` for a session or task record.
fn session_path(row: &Map<String, Value>) -> Result<String, OpsError> {
    let value = field(row, "session_file");
    if !is_truthy(value) {
        return Ok(String::new());
    }
    Ok(normalize_path(&python_text(value)?))
}

// ---------------------------------------------------------------- costs

fn metering_status_is_unknown(row: &Map<String, Value>) -> bool {
    row.get("metering_status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "unpriced" | "unknown" | "unreported"))
}

fn cost_status_blocks(row: &Map<String, Value>) -> bool {
    row.get("cost_status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "unknown" | "partial" | "unpriced"))
}

/// `known_cost_usd`: never reads absent pricing, raw ticks or a token-bearing
/// zero as free.
fn known_cost_usd(row: &Map<String, Value>) -> Option<f64> {
    if metering_status_is_unknown(row) || cost_status_blocks(row) {
        return None;
    }
    let value = match row.get("estimated_cost_usd") {
        None | Some(Value::Null) => return None,
        Some(Value::Bool(_)) => return None,
        Some(Value::Number(number)) => number.as_f64()?,
        Some(Value::String(text)) => text
            .trim_matches(|character: char| character.is_ascii_whitespace())
            .parse::<f64>()
            .ok()?,
        Some(_) => return None,
    };
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    if value == 0.0
        && row.get("metering_status").and_then(Value::as_str) != Some("priced")
        && row.get("cost_status").and_then(Value::as_str) != Some("known")
    {
        return None;
    }
    Some(value)
}

/// The four cost fields `summarize_costs` returns.
struct CostSummary {
    estimated_cost_usd: Option<f64>,
    known_cost_usd: f64,
    /// Python's `sum([])` is the integer `0`, so the empty case stays an int.
    known_cost_usd_is_integer: bool,
    unknown_cost_record_count: i128,
    cost_status: &'static str,
}

impl CostSummary {
    fn insert_into(&self, fields: &mut Map<String, Value>) -> Result<(), OpsError> {
        fields.insert(
            "estimated_cost_usd".to_owned(),
            self.estimated_cost_usd.map_or(Value::Null, float_value),
        );
        fields.insert(
            "known_cost_usd".to_owned(),
            if self.known_cost_usd_is_integer {
                json!(0)
            } else {
                float_value(self.known_cost_usd)
            },
        );
        fields.insert(
            "unknown_cost_record_count".to_owned(),
            int_value(self.unknown_cost_record_count)?,
        );
        fields.insert("cost_status".to_owned(), json!(self.cost_status));
        Ok(())
    }
}

/// `summarize_costs`.
fn summarize_costs(rows: &[Map<String, Value>]) -> CostSummary {
    let costs: Vec<Option<f64>> = rows.iter().map(known_cost_usd).collect();
    let unknown = i128::try_from(costs.iter().filter(|cost| cost.is_none()).count()).unwrap_or(0);
    let mut subtotals: Vec<f64> = Vec::new();
    for (row, cost) in rows.iter().zip(costs.iter()) {
        if let Some(value) = cost {
            subtotals.push(*value);
        } else if row.get("cost_status").and_then(Value::as_str) == Some("partial") {
            // Nested aggregates keep their measured subtotal, never the
            // unmeasured total; raw ticks are deliberately not consulted.
            let mut probe = Map::new();
            probe.insert(
                "estimated_cost_usd".to_owned(),
                row.get("known_cost_usd").cloned().unwrap_or(Value::Null),
            );
            probe.insert("cost_status".to_owned(), json!("known"));
            if let Some(subtotal) = known_cost_usd(&probe) {
                subtotals.push(subtotal);
            }
        }
    }
    let known = round_to(subtotals.iter().sum(), 6);
    let complete = !rows.is_empty() && unknown == 0;
    CostSummary {
        estimated_cost_usd: if complete { Some(known) } else { None },
        known_cost_usd: known,
        known_cost_usd_is_integer: subtotals.is_empty(),
        unknown_cost_record_count: unknown,
        cost_status: if complete {
            "known"
        } else if subtotals.is_empty() {
            "unknown"
        } else {
            "partial"
        },
    }
}

// ---------------------------------------------------------------- counters

/// Insertion-ordered counter, matching Python's `Counter.most_common` tie
/// order: by count descending, first-seen first.
#[derive(Default, Clone)]
struct Counter {
    entries: Vec<(String, i128)>,
}

impl Counter {
    fn add(&mut self, key: &str, amount: i128) {
        match self.entries.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 += amount,
            None => self.entries.push((key.to_owned(), amount)),
        }
    }

    fn most_common(&self, limit: usize) -> Vec<(String, i128)> {
        let mut ranked = self.entries.clone();
        // `sort_by` is stable, so equal counts keep the first-seen order.
        ranked.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        ranked.truncate(limit);
        ranked
    }

    fn to_map(&self) -> Map<String, Value> {
        self.entries
            .iter()
            .map(|(key, count)| {
                (
                    key.clone(),
                    i64::try_from(*count).map_or(Value::Null, |count| json!(count)),
                )
            })
            .collect()
    }
}

fn counts_to_value(counts: &BTreeMap<String, i128>) -> Result<Map<String, Value>, OpsError> {
    counts
        .iter()
        .map(|(key, count)| Ok((key.clone(), int_value(*count)?)))
        .collect()
}

fn bump(counts: &mut BTreeMap<String, i128>, key: String) {
    *counts.entry(key).or_insert(0) += 1;
}

/// `str(row.get(key) or fallback)`.
fn text_or(row: &Map<String, Value>, key: &str, fallback: &str) -> Result<String, OpsError> {
    let value = field(row, key);
    if is_truthy(value) {
        python_text(value)
    } else {
        Ok(fallback.to_owned())
    }
}

/// `str(task.get("agent_name") or task.get("agent_id") or "unknown")`.
fn agent_name(task: &Map<String, Value>) -> Result<String, OpsError> {
    for key in ["agent_name", "agent_id"] {
        let value = field(task, key);
        if is_truthy(value) {
            return python_text(value);
        }
    }
    Ok("unknown".to_owned())
}

/// `str(task.get("completed_at") or "")`, compared as text for duplicates.
fn completed_at_text(task: &Map<String, Value>) -> Result<String, OpsError> {
    let value = field(task, "completed_at");
    if is_truthy(value) {
        python_text(value)
    } else {
        Ok(String::new())
    }
}

fn status_is(status: &str, set: &[&str]) -> bool {
    let lowered = status.to_lowercase();
    set.contains(&lowered.as_str())
}

const FAILED_STATUSES: [&str; 2] = ["failed", "error"];
const CANCELLED_STATUSES: [&str; 2] = ["cancelled", "canceled"];
const COMPLETED_STATUSES: [&str; 4] = ["completed", "done", "success", "succeeded"];

/// `session.get("usage_by_model") or []`, as the usage rows the rollup reads.
fn usage_rows(session: &Map<String, Value>) -> Result<Vec<Map<String, Value>>, OpsError> {
    let value = field(session, "usage_by_model");
    if !is_truthy(value) {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
    items
        .iter()
        .map(|item| {
            item.as_object()
                .cloned()
                .ok_or_else(|| OpsError::invalid_request(MALFORMED))
        })
        .collect()
}

/// Python `items[:top_n]`, including a negative `top_n` that drops from the end.
fn python_slice<T>(items: &[T], top_n: i64) -> &[T] {
    let length = i128::try_from(items.len()).unwrap_or(i128::MAX);
    let end = if top_n >= 0 {
        i128::from(top_n).min(length)
    } else {
        (length + i128::from(top_n)).max(0)
    };
    &items[..usize::try_from(end).unwrap_or(0)]
}

// ---------------------------------------------------------------- attribution

/// One agent's rollup while the document is built.
#[derive(Default)]
struct AgentRollup {
    session_count: i128,
    sessions_missing_usage: i128,
    total_tokens: i128,
    estimated_cost_usd: f64,
    mapped_task_ids: BTreeSet<String>,
    mapped_status_counts: BTreeMap<String, i128>,
    provider_counts: Counter,
    model_counts: Counter,
    cost_records: Vec<Map<String, Value>>,
    window_status_counts: BTreeMap<String, i128>,
    window_kind_counts: BTreeMap<String, i128>,
    window_error_counts: Counter,
}

/// `attribute_sessions_to_agent_tasks(session_records, task_records, top_n)`.
pub fn attribute_sessions_to_agent_tasks(
    session_records: &[Map<String, Value>],
    task_records: &[Map<String, Value>],
    top_n: i64,
) -> Result<Value, OpsError> {
    let session_paths: Vec<String> = session_records
        .iter()
        .map(session_path)
        .collect::<Result<Vec<_>, _>>()?;
    let mut tasks_by_path: BTreeMap<String, usize> = BTreeMap::new();
    let mut duplicate_session_task_links: i128 = 0;
    for (index, task) in task_records.iter().enumerate() {
        let path = session_path(task)?;
        if path.is_empty() {
            continue;
        }
        if let Some(&kept) = tasks_by_path.get(&path) {
            duplicate_session_task_links += 1;
            // `<=` keeps the task already held for this path.
            if completed_at_text(task)? <= completed_at_text(&task_records[kept])? {
                continue;
            }
        }
        tasks_by_path.insert(path, index);
    }

    let mut agents: BTreeMap<String, AgentRollup> = BTreeMap::new();
    for task in task_records {
        if !is_truthy(field(task, "in_window")) {
            continue;
        }
        let rollup = agents.entry(agent_name(task)?).or_default();
        let status = text_or(task, "status", "unknown")?;
        bump(&mut rollup.window_status_counts, status);
        let kind = text_or(task, "kind", "unknown")?;
        bump(&mut rollup.window_kind_counts, kind);
        let error_code = field(task, "error_code");
        if is_truthy(error_code) {
            rollup.window_error_counts.add(&python_text(error_code)?, 1);
        }
    }

    let mut matched_paths: BTreeSet<String> = BTreeSet::new();
    for (session, path) in session_records.iter().zip(session_paths.iter()) {
        let Some(&index) = tasks_by_path.get(path) else {
            continue;
        };
        matched_paths.insert(path.clone());
        let task = &task_records[index];
        let rollup = agents.entry(agent_name(task)?).or_default();
        rollup.cost_records.push(session.clone());
        rollup.session_count += 1;
        rollup.sessions_missing_usage +=
            i128::from(u8::from(is_truthy(field(session, "missing_usage"))));
        rollup.total_tokens += python_int(session.get("total_tokens"))?;
        rollup.estimated_cost_usd += known_cost_usd(session).unwrap_or(0.0);
        let task_id = field(task, "task_id");
        if is_truthy(task_id) {
            rollup.mapped_task_ids.insert(python_text(task_id)?);
        }
        let status = text_or(task, "status", "unknown")?;
        bump(&mut rollup.mapped_status_counts, status);
        for usage in usage_rows(session)? {
            let provider = text_or(&usage, "provider", "unknown")?;
            let model = text_or(&usage, "model", "unknown")?;
            let tokens = python_int(usage.get("total_tokens"))?;
            rollup.provider_counts.add(&provider, tokens);
            rollup
                .model_counts
                .add(&format!("{provider}/{model}"), tokens);
        }
    }

    let total_sessions = i128::try_from(session_records.len()).unwrap_or(i128::MAX);
    let mut total_tokens: i128 = 0;
    for session in session_records {
        total_tokens += python_int(session.get("total_tokens"))?;
    }
    let total_cost = summarize_costs(session_records).estimated_cost_usd;
    let matched_records: Vec<&Map<String, Value>> = session_records
        .iter()
        .zip(session_paths.iter())
        .filter(|(_, path)| matched_paths.contains(*path))
        .map(|(session, _)| session)
        .collect();
    let unmatched_records: Vec<&Map<String, Value>> = session_records
        .iter()
        .zip(session_paths.iter())
        .filter(|(_, path)| !matched_paths.contains(*path))
        .map(|(session, _)| session)
        .collect();
    let matched_session_count = i128::try_from(matched_records.len()).unwrap_or(i128::MAX);
    let mut matched_tokens: i128 = 0;
    for session in &matched_records {
        matched_tokens += python_int(session.get("total_tokens"))?;
    }
    let matched_owned: Vec<Map<String, Value>> = matched_records
        .iter()
        .map(|session| (*session).clone())
        .collect();
    let unmatched_owned: Vec<Map<String, Value>> = unmatched_records
        .iter()
        .map(|session| (*session).clone())
        .collect();
    let matched_cost = summarize_costs(&matched_owned).estimated_cost_usd;

    let mut rows: Vec<(Value, Option<f64>, i128)> = Vec::new();
    for (name, rollup) in &agents {
        let (row, cost) = agent_row(name, rollup, total_cost)?;
        rows.push((row, cost, rollup.total_tokens));
    }
    rows.sort_by(|left, right| {
        right
            .1
            .unwrap_or(0.0)
            .partial_cmp(&left.1.unwrap_or(0.0))
            .unwrap_or(Ordering::Equal)
            .then_with(|| right.2.cmp(&left.2))
    });

    let mut unmatched_keys: Vec<(i128, f64)> = Vec::new();
    for session in &unmatched_owned {
        unmatched_keys.push((
            python_int(session.get("total_tokens"))?,
            python_float(field(session, "estimated_cost_usd"))?,
        ));
    }
    let mut order: Vec<usize> = (0..unmatched_owned.len()).collect();
    order.sort_by(|left, right| {
        let left = unmatched_keys[*left];
        let right = unmatched_keys[*right];
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| right.0.cmp(&left.0))
    });
    let unmatched: Vec<Map<String, Value>> = order
        .into_iter()
        .map(|index| unmatched_owned[index].clone())
        .collect();

    let mut window_error_code_counts: BTreeMap<String, i128> = BTreeMap::new();
    for rollup in agents.values() {
        for (code, count) in &rollup.window_error_counts.entries {
            *window_error_code_counts.entry(code.clone()).or_insert(0) += count;
        }
    }

    let mut top_sessions: Vec<Value> = Vec::new();
    for session in python_slice(&unmatched, top_n) {
        top_sessions.push(compact_session(session)?);
    }

    let mut document = Map::new();
    document.insert("session_count".to_owned(), int_value(total_sessions)?);
    document.insert(
        "matched_session_count".to_owned(),
        int_value(matched_session_count)?,
    );
    document.insert(
        "matched_session_rate".to_owned(),
        float_value(if total_sessions == 0 {
            0.0
        } else {
            round_to(matched_session_count as f64 / total_sessions as f64, 4)
        }),
    );
    document.insert("total_tokens".to_owned(), int_value(total_tokens)?);
    document.insert("matched_tokens".to_owned(), int_value(matched_tokens)?);
    document.insert(
        "matched_token_rate".to_owned(),
        float_value(if total_tokens == 0 {
            0.0
        } else {
            round_to(matched_tokens as f64 / total_tokens as f64, 4)
        }),
    );
    // Python spreads `summarize_costs(session_records)` here; the matched and
    // unmatched estimates stay separate fields below.
    summarize_costs(session_records).insert_into(&mut document)?;
    document.insert(
        "matched_cost_usd".to_owned(),
        matched_cost.map_or(Value::Null, float_value),
    );
    document.insert(
        "matched_cost_rate".to_owned(),
        match (total_cost.filter(|cost| *cost != 0.0), matched_cost) {
            (Some(total), Some(matched)) => float_value(round_to(matched / total, 4)),
            _ => Value::Null,
        },
    );
    document.insert(
        "unmatched_session_count".to_owned(),
        int_value(i128::try_from(unmatched.len()).unwrap_or(i128::MAX))?,
    );
    document.insert(
        "unmatched_tokens".to_owned(),
        int_value(total_tokens - matched_tokens)?,
    );
    document.insert(
        "unmatched_cost_usd".to_owned(),
        summarize_costs(&unmatched)
            .estimated_cost_usd
            .map_or(Value::Null, float_value),
    );
    document.insert(
        "duplicate_session_task_links".to_owned(),
        int_value(duplicate_session_task_links)?,
    );
    document.insert(
        "window_error_code_counts".to_owned(),
        Value::Object(counts_to_value(&window_error_code_counts)?),
    );
    document.insert(
        "agent_summary".to_owned(),
        Value::Array(
            python_slice(&rows, top_n)
                .iter()
                .map(|(row, _, _)| row.clone())
                .collect(),
        ),
    );
    document.insert(
        "unmatched_top_sessions".to_owned(),
        Value::Array(top_sessions),
    );
    document.insert("raw_conversation_fields_collected".to_owned(), json!(false));
    Ok(Value::Object(document))
}

/// The agent row and the `estimated_cost_usd` that is also its first sort key.
fn agent_row(
    name: &str,
    rollup: &AgentRollup,
    total_cost: Option<f64>,
) -> Result<(Value, Option<f64>), OpsError> {
    let cost_summary = summarize_costs(&rollup.cost_records);
    let cost = cost_summary.estimated_cost_usd;
    let mapped_completion_count: i128 = rollup
        .mapped_status_counts
        .iter()
        .filter(|(status, _)| status_is(status, &COMPLETED_STATUSES))
        .map(|(_, count)| *count)
        .sum();
    let window_task_count: i128 = rollup.window_status_counts.values().sum();
    let window_failure_count: i128 = rollup
        .window_status_counts
        .iter()
        .filter(|(status, _)| status_is(status, &FAILED_STATUSES))
        .map(|(_, count)| *count)
        .sum();
    let window_cancelled_count: i128 = rollup
        .window_status_counts
        .iter()
        .filter(|(status, _)| status_is(status, &CANCELLED_STATUSES))
        .map(|(_, count)| *count)
        .sum();
    let window_completed_count: i128 = rollup
        .window_status_counts
        .iter()
        .filter(|(status, _)| status_is(status, &COMPLETED_STATUSES))
        .map(|(_, count)| *count)
        .sum();
    let failure_rate_denominator = window_completed_count + window_failure_count;
    let tokens = rollup.total_tokens;

    let mut row = Map::new();
    row.insert("agent".to_owned(), json!(name));
    row.insert("session_count".to_owned(), int_value(rollup.session_count)?);
    row.insert(
        "sessions_missing_usage".to_owned(),
        int_value(rollup.sessions_missing_usage)?,
    );
    row.insert(
        "mapped_task_count".to_owned(),
        int_value(i128::try_from(rollup.mapped_task_ids.len()).unwrap_or(i128::MAX))?,
    );
    row.insert(
        "mapped_completion_count".to_owned(),
        int_value(mapped_completion_count)?,
    );
    row.insert(
        "mapped_status_counts".to_owned(),
        Value::Object(counts_to_value(&rollup.mapped_status_counts)?),
    );
    row.insert(
        "window_task_count".to_owned(),
        int_value(window_task_count)?,
    );
    row.insert(
        "window_task_status_counts".to_owned(),
        Value::Object(counts_to_value(&rollup.window_status_counts)?),
    );
    row.insert(
        "window_task_kind_counts".to_owned(),
        Value::Object(counts_to_value(&rollup.window_kind_counts)?),
    );
    row.insert(
        "window_error_code_counts".to_owned(),
        Value::Object(rollup.window_error_counts.to_map()),
    );
    row.insert(
        "window_failure_count".to_owned(),
        int_value(window_failure_count)?,
    );
    row.insert(
        "window_cancelled_count".to_owned(),
        int_value(window_cancelled_count)?,
    );
    row.insert(
        "window_failure_rate".to_owned(),
        float_value(if failure_rate_denominator == 0 {
            0.0
        } else {
            round_to(
                window_failure_count as f64 / failure_rate_denominator as f64,
                4,
            )
        }),
    );
    row.insert("total_tokens".to_owned(), int_value(tokens)?);
    cost_summary.insert_into(&mut row)?;
    row.insert(
        "cost_share".to_owned(),
        match (total_cost.filter(|total| *total != 0.0), cost) {
            (Some(total), Some(cost)) => float_value(round_to(cost / total, 4)),
            _ => Value::Null,
        },
    );
    row.insert(
        "tokens_per_mapped_completion".to_owned(),
        if mapped_completion_count == 0 {
            Value::Null
        } else {
            int_value(round_int(tokens as f64 / mapped_completion_count as f64))?
        },
    );
    row.insert(
        "cost_per_mapped_completion_usd".to_owned(),
        match (mapped_completion_count, cost) {
            (0, _) | (_, None) => Value::Null,
            (count, Some(cost)) => float_value(round_to(cost / count as f64, 6)),
        },
    );
    row.insert(
        "top_providers".to_owned(),
        Value::Object(
            rollup
                .provider_counts
                .most_common(3)
                .into_iter()
                .map(|(provider, count)| {
                    (
                        provider,
                        i64::try_from(count).map_or(Value::Null, |count| json!(count)),
                    )
                })
                .collect(),
        ),
    );
    row.insert(
        "top_models".to_owned(),
        Value::Object(
            rollup
                .model_counts
                .most_common(3)
                .into_iter()
                .map(|(model, count)| {
                    (
                        model,
                        i64::try_from(count).map_or(Value::Null, |count| json!(count)),
                    )
                })
                .collect(),
        ),
    );
    Ok((Value::Object(row), cost))
}

/// The compact unmatched-session row, with Python's `(None, "", 0, 0.0)` drops.
fn compact_session(session: &Map<String, Value>) -> Result<Value, OpsError> {
    let mut compact = Map::new();
    for key in [
        "session_id",
        "session_file",
        "total_tokens",
        "estimated_cost_usd",
        "model_provider",
        "model_name",
    ] {
        let value = field(session, key);
        let dropped = match value {
            Value::Null => true,
            Value::String(text) => text.is_empty(),
            Value::Number(number) => number.as_f64().is_none_or(|value| value == 0.0),
            Value::Bool(flag) => !*flag,
            Value::Array(_) | Value::Object(_) => false,
        };
        if !dropped {
            compact.insert(key.to_owned(), value.clone());
        }
    }
    Ok(Value::Object(compact))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_matches_python_pathlib() {
        assert_eq!(normalize_path(""), "");
        assert_eq!(normalize_path("A/Session.JSONL"), "a/session.jsonl");
        assert_eq!(normalize_path("a//b"), "a/b");
        assert_eq!(normalize_path("./a/"), "a");
        assert_eq!(normalize_path("a\\b\\c"), "a/b/c");
        assert_eq!(normalize_path("a/../b"), "a/../b");
        assert_eq!(normalize_path("."), ".");
        assert_eq!(normalize_path("/root/"), "/root");
    }

    #[test]
    fn python_slice_keeps_python_negative_indexing() {
        let items = [1, 2, 3];
        assert_eq!(python_slice(&items, 2), [1, 2]);
        assert!(python_slice(&items, 0).is_empty());
        assert_eq!(python_slice(&items, -1), [1, 2]);
        assert!(python_slice(&items, -5).is_empty());
        assert_eq!(python_slice(&items, 9), [1, 2, 3]);
    }

    #[test]
    fn rounding_matches_python_round() {
        assert_eq!(round_to(1.0 / 3.0, 4), 0.3333);
        assert_eq!(round_to(0.0249995, 6), 0.025);
        assert_eq!(round_int(2000.0 / 1.0), 2000);
        // Python's `round()` with no digits breaks ties to even.
        assert_eq!(round_int(0.5), 0);
        assert_eq!(round_int(1.5), 2);
        assert_eq!(round_int(2.5), 2);
    }

    #[test]
    fn empty_costs_keep_the_python_integer_zero() {
        let summary = summarize_costs(&[]);
        assert_eq!(summary.estimated_cost_usd, None);
        assert_eq!(summary.cost_status, "unknown");
        assert!(summary.known_cost_usd_is_integer);
    }

    #[test]
    fn usage_rows_fall_back_to_unknown_provider_and_model() {
        // A compacted usage row may omit both keys; Python's `or "unknown"`
        // still counts it, which is what the rollup has to reproduce.
        let tasks = vec![Map::from_iter([(
            "session_file".to_owned(),
            json!("a.jsonl"),
        )])];
        let mut usage = Map::new();
        usage.insert("total_tokens".to_owned(), json!(7));
        let sessions = vec![Map::from_iter([
            ("session_file".to_owned(), json!("a.jsonl")),
            ("total_tokens".to_owned(), json!(7)),
            (
                "usage_by_model".to_owned(),
                Value::Array(vec![Value::Object(usage)]),
            ),
        ])];
        let result = attribute_sessions_to_agent_tasks(&sessions, &tasks, DEFAULT_TOP_N)
            .expect("valid request");
        let row = &result["agent_summary"][0];
        assert_eq!(row["top_providers"], json!({ "unknown": 7 }));
        assert_eq!(row["top_models"], json!({ "unknown/unknown": 7 }));
    }

    #[test]
    fn attribution_reads_no_files_and_echoes_unknown_paths() {
        // A session under a home-shaped path is never opened; it simply stays
        // unmatched because no task names it.
        let sessions = vec![Map::from_iter([
            (
                "session_file".to_owned(),
                json!("C:\\Synthetic\\Sessions\\20260829T000000-ab12cd.jsonl"),
            ),
            ("total_tokens".to_owned(), json!(11)),
            ("estimated_cost_usd".to_owned(), json!(0.5)),
        ])];
        let result = attribute_sessions_to_agent_tasks(&sessions, &[], DEFAULT_TOP_N)
            .expect("valid request");
        assert_eq!(result["unmatched_session_count"], json!(1));
        assert_eq!(
            result["unmatched_top_sessions"][0]["total_tokens"],
            json!(11)
        );
        assert_eq!(
            result["unmatched_top_sessions"][0]["session_file"],
            json!("C:\\Synthetic\\Sessions\\20260829T000000-ab12cd.jsonl")
        );
        assert_eq!(result["agent_summary"], json!([]));
    }

    #[test]
    fn invalid_requests_are_rejected() {
        assert!(handle(json!([])).is_err());
        assert!(handle(json!({"op": "nope"})).is_err());
        assert!(handle(json!({"op": "attribute_sessions_to_agent_tasks"})).is_err());
        assert!(handle(json!({
            "op": "attribute_sessions_to_agent_tasks",
            "session_records": {},
            "task_records": []
        }))
        .is_err());
        assert!(handle(json!({
            "op": "attribute_sessions_to_agent_tasks",
            "session_records": [],
            "task_records": [],
            "top_n": "5"
        }))
        .is_err());
        assert!(handle(json!({
            "op": "attribute_sessions_to_agent_tasks",
            "session_records": [{"total_tokens": [1]}],
            "task_records": []
        }))
        .is_err());
    }
}
