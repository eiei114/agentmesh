//! Log-aware feedback-to-session join decisions ported from
//! `log_aware_token_efficiency_common.py`.
//!
//! The crate ports `normalize_path`, `_event_session_paths`,
//! `_event_join_keys`, `_unique_strings`, `_compact_joined_record` with the
//! cost helper `known_cost_usd` it calls, and `join_sessions_with_feedback`.
//! A request carries the session records and feedback events the vault wrapper
//! already built; session-file reads, `~/.multica` lookups and every Multica
//! call stay in the wrapper, so the crate has no file, shell, network, Multica
//! or git side effects. Python remains the authority until a separate owner
//! decision switches a controller.
//!
//! Where Python raises `TypeError`, `ValueError` or `AttributeError` on a
//! malformed value, the port reports an `invalid_request` error with
//! [`MALFORMED_MESSAGE`].
//!
//! Known bounds:
//!
//! - integers are held as `i128`; an output integer must fit `i64`, and `int()`
//!   text accepts an optional ASCII sign with digits and single underscores;
//! - a JSON literal `NaN`, `Infinity` or `-Infinity` is not accepted by the
//!   port's JSON reader, so such a value behaves as a malformed string;
//! - `normalize_path` keeps Windows semantics: both `/` and `\` separate,
//!   repeated separators and `.` segments collapse, a trailing separator is
//!   dropped, and `~` is not expanded because the crate reads no environment;
//! - `_unique_strings` and the `modified_at` sort key stringify scalars only; a
//!   list or object there is rejected, where Python would build its `repr`;
//! - a key list (`selected_issue_keys`, `pr_urls`, ...) must be a JSON array;
//!   Python would iterate a stray string character by character;
//! - a `warnings` value must be a JSON array; Python would iterate a stray
//!   string character by character.

use std::collections::HashMap;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// Message used where Python raises on a malformed value or container shape.
pub const MALFORMED_MESSAGE: &str = "malformed input value";

/// Default `top_n` of the Python keyword argument.
pub const DEFAULT_TOP_N: i64 = 10;

static NULL: Value = Value::Null;

fn malformed() -> OpsError {
    OpsError::invalid_request(MALFORMED_MESSAGE)
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `value not in (None, "", [], 0, 0.0)`.
///
/// Python compares by equality, so `False` equals `0` and is dropped too.
fn is_dropped(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !*flag,
        Value::Number(number) => number.as_f64().is_some_and(|float| float == 0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(_) => false,
    }
}

fn insert_unless_dropped(map: &mut Map<String, Value>, key: &str, value: Value) {
    if !is_dropped(&value) {
        map.insert(key.to_owned(), value);
    }
}

/// Python `str()` for the scalars this port stringifies.
fn scalar_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Array(_) | Value::Object(_) => Err(malformed()),
    }
}

/// Python whitespace as accepted around `int()` / `float()` text.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// ASCII whitespace plus the extra separators Python's `str.strip` removes.
fn py_trim(text: &str) -> &str {
    text.trim_matches(py_space)
}

/// Digits with single underscores between digits, as Python numeric text allows.
fn strip_underscores(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, &c) in chars.iter().enumerate() {
        if c == '_' {
            let before = index.checked_sub(1).and_then(|i| chars.get(i));
            let after = chars.get(index + 1);
            let digit = |c: Option<&char>| c.is_some_and(char::is_ascii_digit);
            if !digit(before) || !digit(after) {
                return None;
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn parse_py_int(text: &str) -> Result<i128, OpsError> {
    let trimmed = py_trim(text);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let digits = strip_underscores(digits).ok_or_else(malformed)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed());
    }
    let magnitude: i128 = digits.parse().map_err(|_| malformed())?;
    Ok(if negative { -magnitude } else { magnitude })
}

fn parse_py_float(text: &str) -> Option<f64> {
    let cleaned = strip_underscores(py_trim(text))?;
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// `int(value or 0)`.
fn int_or_zero(value: &Value) -> Result<i128, OpsError> {
    match value {
        Value::Null => Ok(0),
        Value::Bool(flag) => Ok(i128::from(*flag)),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Ok(i128::from(int))
            } else if let Some(int) = number.as_u64() {
                Ok(i128::from(int))
            } else {
                let float = number.as_f64().ok_or_else(malformed)?;
                if !float.is_finite() || float.abs() >= 1.0e38 {
                    return Err(malformed());
                }
                #[allow(clippy::cast_possible_truncation)]
                Ok(float.trunc() as i128)
            }
        }
        Value::String(text) if text.is_empty() => Ok(0),
        Value::String(text) => parse_py_int(text),
        Value::Array(items) if items.is_empty() => Ok(0),
        Value::Object(map) if map.is_empty() => Ok(0),
        Value::Array(_) | Value::Object(_) => Err(malformed()),
    }
}

/// `float(value or 0.0)`.
fn float_or_zero(value: &Value) -> Result<f64, OpsError> {
    match value {
        Value::Null => Ok(0.0),
        Value::Bool(flag) => Ok(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64().ok_or_else(malformed),
        Value::String(text) if text.is_empty() => Ok(0.0),
        Value::String(text) => parse_py_float(text).ok_or_else(malformed),
        Value::Array(items) if items.is_empty() => Ok(0.0),
        Value::Object(map) if map.is_empty() => Ok(0.0),
        Value::Array(_) | Value::Object(_) => Err(malformed()),
    }
}

fn json_int(value: i128) -> Result<Value, OpsError> {
    let int = i64::try_from(value).map_err(|_| malformed())?;
    Ok(Value::Number(Number::from(int)))
}

fn json_float(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Python `normalize_path` for one string value: separators become `/`,
/// repeated separators and `.` segments collapse, a trailing separator is
/// dropped, and the result is lowercased. `~` is not expanded.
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

/// `normalize_path(value)` for a JSON value: a falsy value gives `""`.
fn normalize_path_value(value: &Value) -> Result<String, OpsError> {
    if !truthy(value) {
        return Ok(String::new());
    }
    Ok(normalize_path(&scalar_str(value)?))
}

/// Python `_unique_strings`: drop `None`, trim, drop empty and duplicates in
/// first-seen order.
pub fn unique_strings(values: &[Value]) -> Result<Vec<String>, OpsError> {
    let mut seen: Vec<String> = Vec::new();
    for value in values {
        if value.is_null() {
            continue;
        }
        let text = py_trim(&scalar_str(value)?).to_owned();
        if text.is_empty() || seen.contains(&text) {
            continue;
        }
        seen.push(text);
    }
    Ok(seen)
}

/// Python `_event_session_paths`: the normalized `session_file`, when present.
pub fn event_session_paths(event: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    let value = event.get("session_file").unwrap_or(&NULL);
    if !truthy(value) {
        return Ok(Vec::new());
    }
    Ok(vec![normalize_path_value(value)?])
}

/// Join keys of one feedback event, in the Python order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinKeys {
    /// Issue keys from the event and its issue-key lists.
    pub issue_keys: Vec<String>,
    /// Run ids of the event.
    pub run_ids: Vec<String>,
    /// Pull-request URLs of the event.
    pub pr_urls: Vec<String>,
    /// Same-scope keys of the event.
    pub same_scope_keys: Vec<String>,
}

impl JoinKeys {
    /// The document `handle` returns for the `event_join_keys` operation.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "issue_keys": self.issue_keys,
            "run_ids": self.run_ids,
            "pr_urls": self.pr_urls,
            "same_scope_keys": self.same_scope_keys,
        })
    }
}

/// `event.get(key) or []` for a key that Python extends with.
fn key_list(event: &Map<String, Value>, key: &str) -> Result<Vec<Value>, OpsError> {
    match event.get(key) {
        None => Ok(Vec::new()),
        Some(value) if !truthy(value) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(_) => Err(malformed()),
    }
}

/// Python `_event_join_keys`.
pub fn event_join_keys(event: &Map<String, Value>) -> Result<JoinKeys, OpsError> {
    let mut issue_keys = vec![event.get("issue_key").unwrap_or(&NULL).clone()];
    issue_keys.push(event.get("issue_identifier").unwrap_or(&NULL).clone());
    for key in [
        "selected_issue_keys",
        "duplicate_issue_keys",
        "no_action_issue_keys",
        "rerouted_issue_keys",
    ] {
        issue_keys.extend(key_list(event, key)?);
    }
    let run_ids = vec![event.get("run_id").unwrap_or(&NULL).clone()];
    let mut pr_urls = vec![event.get("pr_url").unwrap_or(&NULL).clone()];
    pr_urls.extend(key_list(event, "pr_urls")?);
    let mut same_scope_keys = vec![event.get("same_scope_key").unwrap_or(&NULL).clone()];
    same_scope_keys.extend(key_list(event, "same_scope_keys")?);
    Ok(JoinKeys {
        issue_keys: unique_strings(&issue_keys)?,
        run_ids: unique_strings(&run_ids)?,
        pr_urls: unique_strings(&pr_urls)?,
        same_scope_keys: unique_strings(&same_scope_keys)?,
    })
}

/// Python `known_cost_usd`: absent pricing, raw ticks and a token-bearing zero
/// are never read as free.
pub fn known_cost_usd(row: &Map<String, Value>) -> Option<f64> {
    let status = |key: &str| row.get(key).and_then(Value::as_str);
    if matches!(
        status("metering_status"),
        Some("unpriced" | "unknown" | "unreported")
    ) || matches!(
        status("cost_status"),
        Some("unknown" | "partial" | "unpriced")
    ) {
        return None;
    }
    let value = row.get("estimated_cost_usd").unwrap_or(&NULL);
    let float = match value {
        Value::Null | Value::Bool(_) => return None,
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => parse_py_float(text)?,
        Value::Array(_) | Value::Object(_) => return None,
    };
    if !float.is_finite() || float < 0.0 {
        return None;
    }
    if float == 0.0
        && status("metering_status") != Some("priced")
        && status("cost_status") != Some("known")
    {
        return None;
    }
    Some(float)
}

/// Python `a or b or c`: the first truthy field, else `None`.
fn first_truthy(map: &Map<String, Value>, keys: &[&str]) -> Value {
    for key in keys {
        if let Some(value) = map.get(*key) {
            if truthy(value) {
                return value.clone();
            }
        }
    }
    Value::Null
}

/// `value or {}` for a session record: a falsy value is the empty record.
fn session_map(value: Option<&Value>) -> Result<Option<&Map<String, Value>>, OpsError> {
    match value {
        None => Ok(None),
        Some(value) if !truthy(value) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(malformed()),
    }
}

fn session_get<'a>(session: Option<&'a Map<String, Value>>, key: &str) -> &'a Value {
    session.and_then(|map| map.get(key)).unwrap_or(&NULL)
}

/// `warnings or []` deduplicated in first-seen order.
fn dedupe_warnings(value: &Value) -> Result<Vec<Value>, OpsError> {
    if !truthy(value) {
        return Ok(Vec::new());
    }
    let Value::Array(items) = value else {
        return Err(malformed());
    };
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    Ok(out)
}

/// Python `_compact_joined_record`.
pub fn compact_joined_record(
    event: &Map<String, Value>,
    session: Option<&Value>,
    join_method: &str,
) -> Result<Map<String, Value>, OpsError> {
    let session = session_map(session)?;
    let empty = Map::new();
    let local_tokens = int_or_zero(session_get(session, "total_tokens"))?;
    let event_tokens = int_or_zero(event.get("total_tokens").unwrap_or(&NULL))?;
    let local_cost = known_cost_usd(session.unwrap_or(&empty));
    let event_cost = known_cost_usd(event);
    let join_keys = event_join_keys(event)?;
    let mut out = Map::new();
    insert_unless_dropped(
        &mut out,
        "join_method",
        Value::String(join_method.to_owned()),
    );
    insert_unless_dropped(
        &mut out,
        "controller",
        first_truthy(event, &["controller", "source"]),
    );
    insert_unless_dropped(
        &mut out,
        "issue_keys",
        Value::Array(
            join_keys
                .issue_keys
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    insert_unless_dropped(
        &mut out,
        "pr_url",
        event.get("pr_url").unwrap_or(&NULL).clone(),
    );
    insert_unless_dropped(
        &mut out,
        "same_scope_key",
        event.get("same_scope_key").unwrap_or(&NULL).clone(),
    );
    insert_unless_dropped(
        &mut out,
        "routed_agent",
        first_truthy(event, &["routed_agent", "agent_selected", "route_selected"]),
    );
    insert_unless_dropped(
        &mut out,
        "result_type",
        first_truthy(event, &["result_type", "feedback_code"]),
    );
    insert_unless_dropped(
        &mut out,
        "run_id",
        event.get("run_id").unwrap_or(&NULL).clone(),
    );
    let session_file = match event.get("session_file") {
        Some(value) if truthy(value) => value.clone(),
        _ => session_get(session, "session_file").clone(),
    };
    insert_unless_dropped(&mut out, "session_file", session_file);
    insert_unless_dropped(
        &mut out,
        "session_id",
        session_get(session, "session_id").clone(),
    );
    insert_unless_dropped(&mut out, "event_total_tokens", json_int(event_tokens)?);
    insert_unless_dropped(&mut out, "local_total_tokens", json_int(local_tokens)?);
    if let Some(cost) = event_cost {
        insert_unless_dropped(&mut out, "event_estimated_cost_usd", json_float(cost));
    }
    if let Some(cost) = local_cost {
        insert_unless_dropped(&mut out, "local_estimated_cost_usd", json_float(cost));
    }
    insert_unless_dropped(
        &mut out,
        "warnings",
        Value::Array(dedupe_warnings(session_get(session, "warnings"))?),
    );
    Ok(out)
}

/// Python `_compact_orphan_session` shape used by the join result.
fn compact_orphan_session(session: &Map<String, Value>) -> Result<Value, OpsError> {
    let mut out = Map::new();
    for key in [
        "session_id",
        "session_file",
        "total_tokens",
        "estimated_cost_usd",
    ] {
        insert_unless_dropped(&mut out, key, session.get(key).unwrap_or(&NULL).clone());
    }
    let warnings = session.get("warnings").unwrap_or(&NULL);
    let warnings = if truthy(warnings) {
        warnings.clone()
    } else {
        Value::Array(Vec::new())
    };
    insert_unless_dropped(&mut out, "warnings", warnings);
    Ok(Value::Object(out))
}

/// The `str()` sort key of a session record: `modified_at`, then
/// `session_file`, then the empty string.
fn session_sort_key(session: &Map<String, Value>) -> Result<String, OpsError> {
    let value = first_truthy(session, &["modified_at", "session_file"]);
    if value.is_null() {
        return Ok(String::new());
    }
    scalar_str(&value)
}

/// Sort key of a joined record: local tokens, event tokens, then both costs.
type TokenSortKey = (i64, i64, f64, f64);

/// Python `[:top_n]` for a non-negative or negative `top_n`.
fn take_top(top_n: i64, len: usize) -> usize {
    if top_n >= 0 {
        usize::try_from(top_n).unwrap_or(usize::MAX).min(len)
    } else {
        let len = i64::try_from(len).unwrap_or(i64::MAX);
        usize::try_from((len + top_n).max(0))
            .unwrap_or(0)
            .min(usize::try_from(len).unwrap_or(0))
    }
}

/// Python `join_sessions_with_feedback(session_records, events, top_n=10)`.
pub fn join_sessions_with_feedback(
    session_records: &[Value],
    events: &[Value],
    top_n: i64,
) -> Result<Value, OpsError> {
    let sessions: Vec<&Map<String, Value>> = session_records
        .iter()
        .map(|record| record.as_object().ok_or_else(malformed))
        .collect::<Result<_, _>>()?;
    let events: Vec<&Map<String, Value>> = events
        .iter()
        .map(|event| event.as_object().ok_or_else(malformed))
        .collect::<Result<_, _>>()?;

    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut sessions_by_issue: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, session) in sessions.iter().enumerate() {
        let session_file = session.get("session_file").unwrap_or(&NULL);
        if truthy(session_file) {
            by_path.insert(normalize_path_value(session_file)?, index);
        }
        let issue_key = session.get("issue_key").unwrap_or(&NULL);
        let issue_key = if truthy(issue_key) {
            py_trim(&scalar_str(issue_key)?).to_uppercase()
        } else {
            String::new()
        };
        if !issue_key.is_empty() {
            sessions_by_issue.entry(issue_key).or_default().push(index);
        }
    }
    for candidates in sessions_by_issue.values_mut() {
        let mut keys: Vec<(String, usize)> = Vec::with_capacity(candidates.len());
        for &index in candidates.iter() {
            keys.push((session_sort_key(sessions[index])?, index));
        }
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        *candidates = keys.into_iter().map(|(_, index)| index).collect();
    }

    let mut by_issue: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_run: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_pr: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_scope: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, event) in events.iter().enumerate() {
        let keys = event_join_keys(event)?;
        for issue_key in keys.issue_keys {
            by_issue.entry(issue_key).or_default().push(index);
        }
        for run_id in keys.run_ids {
            by_run.entry(run_id).or_default().push(index);
        }
        for pr_url in keys.pr_urls {
            by_pr.entry(pr_url).or_default().push(index);
        }
        for scope in keys.same_scope_keys {
            by_scope.entry(scope).or_default().push(index);
        }
    }

    let mut joined: Vec<Map<String, Value>> = Vec::new();
    let mut missing_session_warnings: Vec<String> = Vec::new();
    let mut matched_paths: Vec<String> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let mut session: Option<usize> = None;
        let mut join_method = "unmatched";
        for path in event_session_paths(event)? {
            if path.is_empty() {
                continue;
            }
            if let Some(&matched) = by_path.get(&path) {
                session = Some(matched);
                join_method = "session_file";
                if !matched_paths.contains(&path) {
                    matched_paths.push(path);
                }
                break;
            }
            missing_session_warnings.push(format!("missing_session_file:{path}"));
        }
        if session.is_none() {
            let keys = event_join_keys(event)?;
            'workdir: for issue_key in &keys.issue_keys {
                let Some(candidates) = sessions_by_issue.get(&issue_key.to_uppercase()) else {
                    continue;
                };
                for &candidate in candidates {
                    let candidate_path = normalize_path_value(session_get(
                        Some(sessions[candidate]),
                        "session_file",
                    ))?;
                    if candidate_path.is_empty() || matched_paths.contains(&candidate_path) {
                        continue;
                    }
                    session = Some(candidate);
                    join_method = "issue_key_workdir";
                    matched_paths.push(candidate_path);
                    break 'workdir;
                }
            }
            if session.is_none() {
                for issue_key in &keys.issue_keys {
                    if by_issue
                        .get(issue_key)
                        .is_some_and(|list| list.first() == Some(&index))
                    {
                        join_method = "issue_key_context";
                        break;
                    }
                }
                for run_id in &keys.run_ids {
                    if !run_id.is_empty()
                        && by_run.get(run_id).is_some_and(|list| list.contains(&index))
                    {
                        join_method = "run_id_context";
                        break;
                    }
                }
                for pr_url in &keys.pr_urls {
                    if !pr_url.is_empty()
                        && by_pr.get(pr_url).is_some_and(|list| list.contains(&index))
                    {
                        join_method = "issue_pr_context";
                        break;
                    }
                }
                for scope in &keys.same_scope_keys {
                    if !scope.is_empty()
                        && by_scope
                            .get(scope)
                            .is_some_and(|list| list.contains(&index))
                    {
                        join_method = "same_scope_context";
                        break;
                    }
                }
            }
        }
        if join_method != "unmatched" {
            let session_value = session.map(|index| Value::Object(sessions[index].clone()));
            joined.push(compact_joined_record(
                event,
                session_value.as_ref(),
                join_method,
            )?);
        }
    }

    let mut orphan_sessions: Vec<Value> = Vec::new();
    for session in &sessions {
        let path = normalize_path_value(session.get("session_file").unwrap_or(&NULL))?;
        if !matched_paths.contains(&path) {
            orphan_sessions.push(compact_orphan_session(session)?);
        }
    }

    // Python sorts on local tokens, event tokens, then both costs, descending.
    let orphan_count = orphan_sessions.len();
    let joined_count = joined.len();
    let joined_records: Vec<Value> = joined.iter().cloned().map(Value::Object).collect();
    let mut scored: Vec<(TokenSortKey, Map<String, Value>)> = Vec::with_capacity(joined_count);
    for record in joined {
        let token = |field: &str| -> Result<i64, OpsError> {
            let value = int_or_zero(record.get(field).unwrap_or(&NULL))?;
            i64::try_from(value).map_err(|_| malformed())
        };
        let cost = |field: &str| -> Result<f64, OpsError> {
            float_or_zero(record.get(field).unwrap_or(&NULL))
        };
        scored.push((
            (
                token("local_total_tokens")?,
                token("event_total_tokens")?,
                cost("local_estimated_cost_usd")?,
                cost("event_estimated_cost_usd")?,
            ),
            record,
        ));
    }
    // Python's `reverse=True` sort stays stable, so equal keys keep event order.
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let top_token_events: Vec<Value> = scored
        .into_iter()
        .take(take_top(top_n, joined_count))
        .map(|(_, record)| Value::Object(record))
        .collect();

    let mut join_method_counts = Map::new();
    for record in &joined_records {
        if let Some(Value::String(method)) = record.get("join_method") {
            let count = join_method_counts
                .get(method)
                .and_then(Value::as_u64)
                .unwrap_or(0);
            join_method_counts.insert(method.clone(), Value::from(count + 1));
        }
    }

    let mut matched_session_paths = matched_paths.clone();
    matched_session_paths.sort();

    Ok(json!({
        "joined_count": joined_count,
        "joined_session_count": matched_paths.len(),
        "join_method_counts": join_method_counts,
        "joined_records": joined_records,
        "top_token_events": top_token_events,
        "orphan_sessions": orphan_sessions
            .iter()
            .take(take_top(top_n, orphan_count))
            .cloned()
            .collect::<Vec<_>>(),
        "orphan_session_count": orphan_count,
        "matched_session_paths": matched_session_paths,
        "missing_session_warnings": missing_session_warnings,
    }))
}

fn require_object<'a>(
    request: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    match request.get(field) {
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an object"
        ))),
        None => Err(OpsError::invalid_request(format!("{field} is required"))),
    }
}

fn require_array<'a>(
    request: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Vec<Value>, OpsError> {
    match request.get(field) {
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an array"
        ))),
        None => Err(OpsError::invalid_request(format!("{field} is required"))),
    }
}

fn require_string<'a>(request: &'a Map<String, Value>, field: &str) -> Result<&'a str, OpsError> {
    match request.get(field) {
        Some(Value::String(text)) => Ok(text),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a string"
        ))),
        None => Err(OpsError::invalid_request(format!("{field} is required"))),
    }
}

fn top_n_of(request: &Map<String, Value>) -> Result<i64, OpsError> {
    match request.get("top_n") {
        None | Some(Value::Null) => Ok(DEFAULT_TOP_N),
        Some(Value::Number(number)) => number.as_i64().ok_or_else(malformed),
        Some(_) => Err(OpsError::invalid_request("top_n must be an integer")),
    }
}

/// Handle one request document.
///
/// Every request has an `op` string:
///
/// | Operation | Request fields | Result |
/// | --- | --- | --- |
/// | `join_sessions_with_feedback` | `session_records`, `events`, optional `top_n` | join document |
/// | `event_join_keys` | `event` | the four key arrays |
/// | `event_session_paths` | `event` | normalized paths |
/// | `unique_strings` | `values` | de-duplicated strings |
/// | `compact_joined_record` | `event`, `session`, `join_method` | compacted record |
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let map = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let op = require_string(map, "op")?;
    match op {
        "join_sessions_with_feedback" => {
            let session_records = require_array(map, "session_records")?;
            let events = require_array(map, "events")?;
            join_sessions_with_feedback(session_records, events, top_n_of(map)?)
        }
        "event_join_keys" => Ok(event_join_keys(require_object(map, "event")?)?.to_json()),
        "event_session_paths" => Ok(Value::Array(
            event_session_paths(require_object(map, "event")?)?
                .into_iter()
                .map(Value::String)
                .collect(),
        )),
        "unique_strings" => Ok(Value::Array(
            unique_strings(require_array(map, "values")?)?
                .into_iter()
                .map(Value::String)
                .collect(),
        )),
        "compact_joined_record" => {
            let event = require_object(map, "event")?;
            let session = match map.get("session") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value),
            };
            let join_method = require_string(map, "join_method")?;
            Ok(Value::Object(compact_joined_record(
                event,
                session,
                join_method,
            )?))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}
