//! Direct Session Lane run recording core (unstable).
//!
//! This crate ports the pure part of `record-direct-lane-run.py`: the
//! constants, `month_key`, `build_direct_lane_event`,
//! `build_agentmesh_record_input`, `merge_app_line_into_event`,
//! `parse_frontmatter`, `update_frontmatter_scalars`, `_append_body_note` and
//! the text transform inside `patch_source_issue`. Python remains
//! authoritative until a separate owner decision switches a controller.
//!
//! The crate is pure: it reads no file, clock or environment variable and
//! starts no process. App validation through the agentmesh CLI, the month
//! bucket append, file writes and the timestamp stay in the vault wrapper,
//! which passes an explicit `ts` with every request that needs one.
//!
//! Python text semantics that are kept on purpose:
//!
//! - slices such as `ts[:7]` count code points, not bytes;
//! - `str.strip()` and `str.splitlines()` use Python's whitespace and line
//!   boundary sets, which differ from Rust's `trim` and `lines`;
//! - `{value!r}` in the `work_owner` and `result` messages is Python's string
//!   `repr` (see [`py_repr`]; "printable" is approximated by "not a control
//!   character").
//!
//! Documented boundaries where this port is intentionally stricter than
//! Python: a merged `payload.line` that parses to a non-object fails with the
//! same message as invalid JSON (Python raises an uncaught `AttributeError`),
//! and JSON text is parsed by `serde_json`, which rejects the non-standard
//! `NaN`/`Infinity` tokens Python's `json.loads` accepts.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// `RESULTS`.
const RESULTS: [&str; 3] = ["done", "split_required", "blocked"];
/// `RESULTS` as Python formats the tuple in the `ValueError` message.
const RESULTS_REPR: &str = "('done', 'split_required', 'blocked')";
/// `NOTE_PREFIX`.
const NOTE_PREFIX: &str = "- Direct Session Lane run:";
/// `APP_INPUT_SCHEMA_VERSION`.
const APP_INPUT_SCHEMA_VERSION: &str = "lane-run-ledger-input.v0";

const MALFORMED: &str = "request must be a JSON object";

// ---------------------------------------------------------------------------
// Python text helpers
// ---------------------------------------------------------------------------

/// `str.isspace()` for one character: Rust's `White_Space` plus the four
/// information separators `U+001C..U+001F`.
fn py_is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

fn py_lstrip(text: &str) -> &str {
    text.trim_start_matches(py_is_space)
}

fn py_rstrip(text: &str) -> &str {
    text.trim_end_matches(py_is_space)
}

/// `str.splitlines()`: splits on `\n`, `\r`, `\r\n`, `\v`, `\f`, `U+001C..1E`,
/// `U+0085`, `U+2028` and `U+2029` and drops a trailing empty piece.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let is_break = matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !is_break {
            continue;
        }
        lines.push(&text[start..index]);
        let mut next = index + c.len_utf8();
        if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
            chars.next();
            next += 1;
        }
        start = next;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `text[:count]` by code points.
fn py_prefix(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

/// `repr(str)`.
fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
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
            c if c.is_control() => {
                let code = u32::from(c);
                if code <= 0xff {
                    out.push_str(&format!("\\x{code:02x}"));
                } else {
                    out.push_str(&format!("\\u{code:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

// ---------------------------------------------------------------------------
// Request field helpers
// ---------------------------------------------------------------------------

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

/// A required non-empty string (`ts`: the crate never reads the clock).
fn required_ts(object: &Map<String, Value>) -> Result<&str, OpsError> {
    let ts = required_str(object, "ts")?;
    if ts.is_empty() {
        return Err(OpsError::invalid_request("ts must be a non-empty string"));
    }
    Ok(ts)
}

/// An optional string: absent and `null` are `None`, a non-string is invalid.
fn optional_str<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be a string when present"
        ))),
    }
}

/// Python truthiness of an optional string: `None` and `""` are falsy.
fn truthy(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

fn required_object<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    object
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an object")))
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Handle one stdio request.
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
        "build_direct_lane_event" => {
            let repo = required_str(object, "repo")?;
            let source_issue = required_str(object, "source_issue")?;
            let result = required_str(object, "result")?;
            let ts = required_ts(object)?;
            let scope_key = optional_str(object, "scope_key")?;
            let pr_url = optional_str(object, "pr_url")?;
            let session_file = optional_str(object, "session_file")?;
            let note = optional_str(object, "note")?;
            build_direct_lane_event(
                repo,
                source_issue,
                result,
                ts,
                scope_key,
                pr_url,
                session_file,
                note,
            )
        }
        "month_key" => {
            let ts_text = required_str(object, "ts_text")?;
            Ok(json!({ "month_key": month_key(ts_text) }))
        }
        "build_agentmesh_record_input" => {
            let result = required_str(object, "result")?;
            let ts = required_ts(object)?;
            Ok(build_agentmesh_record_input(
                result,
                ts,
                optional_str(object, "scope_key")?,
                optional_str(object, "pr_url")?,
                optional_str(object, "session_file")?,
                optional_str(object, "note")?,
            ))
        }
        "merge_app_line_into_event" => {
            let event = required_object(object, "event")?;
            let payload = required_object(object, "payload")?;
            merge_app_line_into_event(event, payload).map(Value::Object)
        }
        "parse_frontmatter" => {
            let text = required_str(object, "text")?;
            let metadata = parse_frontmatter(text)?;
            Ok(json!({ "metadata": metadata }))
        }
        "update_frontmatter_scalars" => {
            let text = required_str(object, "text")?;
            let updates = parse_updates(object)?;
            let text = update_frontmatter_scalars(text, &updates)?;
            Ok(json!({ "text": text }))
        }
        "append_body_note" => {
            let text = required_str(object, "text")?;
            let note_line = required_str(object, "note_line")?;
            Ok(json!({ "text": append_body_note(text, note_line) }))
        }
        "patch_source_issue" => {
            let text = required_str(object, "text")?;
            let result = required_str(object, "result")?;
            let ts = required_ts(object)?;
            let pr_url = optional_str(object, "pr_url")?;
            let session_file = optional_str(object, "session_file")?;
            let (changed, patched) = patch_source_issue(text, result, ts, pr_url, session_file)?;
            Ok(json!({ "changed": changed, "text": patched }))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

/// `updates` as an ordered array of `[key, value]` string pairs. Like
/// `dict(pairs)`, a repeated key keeps its first position and takes the last
/// value.
fn parse_updates(object: &Map<String, Value>) -> Result<Vec<(String, String)>, OpsError> {
    let malformed =
        || OpsError::invalid_request("updates must be an array of [key, value] strings");
    let pairs = object
        .get("updates")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    let mut updates: Vec<(String, String)> = Vec::new();
    for pair in pairs {
        let pair = pair
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or_else(malformed)?;
        let key = pair[0].as_str().ok_or_else(malformed)?;
        let value = pair[1].as_str().ok_or_else(malformed)?;
        if let Some(existing) = updates.iter_mut().find(|(k, _)| k == key) {
            existing.1 = value.to_string();
        } else {
            updates.push((key.to_string(), value.to_string()));
        }
    }
    Ok(updates)
}

// ---------------------------------------------------------------------------
// Event and App input builders
// ---------------------------------------------------------------------------

/// `month_key(ts_text)`: `ts_text[:7]`.
pub fn month_key(ts_text: &str) -> String {
    py_prefix(ts_text, 7).to_string()
}

/// `build_direct_lane_event`. `ts` is already resolved by the wrapper.
#[allow(clippy::too_many_arguments)]
pub fn build_direct_lane_event(
    repo: &str,
    source_issue: &str,
    result: &str,
    ts: &str,
    scope_key: Option<&str>,
    pr_url: Option<&str>,
    session_file: Option<&str>,
    note: Option<&str>,
) -> Result<Value, OpsError> {
    if !RESULTS.contains(&result) {
        return Err(OpsError::failed(format!(
            "result must be one of {RESULTS_REPR}: {}",
            py_repr(result)
        )));
    }
    let scope_key = truthy(scope_key);
    let pr_url = truthy(pr_url);
    let session_file = truthy(session_file);
    let note = truthy(note);

    let mut parts = vec![
        format!("direct-session-lane result={result}"),
        format!("repo={repo}"),
        format!("source_issue={source_issue}"),
    ];
    if let Some(scope_key) = scope_key {
        parts.push(format!("scope={scope_key}"));
    }
    if let Some(pr_url) = pr_url {
        parts.push(format!("pr={pr_url}"));
    }
    if let Some(note) = note {
        parts.push(note.to_string());
    }

    let mut event = Map::new();
    event.insert("ts".into(), json!(ts));
    event.insert("feedback_version".into(), json!(1));
    event.insert("event_type".into(), json!("direct_session_lane_run"));
    event.insert("project_key".into(), json!(repo));
    event.insert("controller".into(), json!("session"));
    event.insert("run_source".into(), json!("cli"));
    event.insert("result_type".into(), json!(result));
    event.insert(
        "feedback_code".into(),
        json!(format!("direct_lane_{result}")),
    );
    event.insert("feedback_note".into(), json!(parts.join(" ")));
    event.insert("lane".into(), json!("direct"));
    event.insert("repo".into(), json!(repo));
    event.insert("source_issue".into(), json!(source_issue));
    if let Some(scope_key) = scope_key {
        event.insert("scope_key".into(), json!(scope_key));
    }
    if let Some(pr_url) = pr_url {
        event.insert("pr_url".into(), json!(pr_url));
    }
    if let Some(session_file) = session_file {
        event.insert("session_file".into(), json!(session_file));
    }
    Ok(Value::Object(event))
}

/// `build_agentmesh_record_input`. Like Python it does not validate `result`.
pub fn build_agentmesh_record_input(
    result: &str,
    ts: &str,
    scope_key: Option<&str>,
    pr_url: Option<&str>,
    session_file: Option<&str>,
    note: Option<&str>,
) -> Value {
    let mut record = Map::new();
    record.insert("ts".into(), json!(ts));
    record.insert("result".into(), json!(result));
    if let Some(scope_key) = truthy(scope_key) {
        record.insert("scope_key".into(), json!(scope_key));
    }
    if let Some(pr_url) = truthy(pr_url) {
        record.insert("pr_url".into(), json!(pr_url));
    }
    if let Some(session_file) = truthy(session_file) {
        record.insert("session_ref".into(), json!(session_file));
    }
    if let Some(note) = truthy(note) {
        record.insert("note".into(), json!(note));
    }
    json!({
        "schema_version": APP_INPUT_SCHEMA_VERSION,
        "operation": "record",
        "record": record,
    })
}

/// `merge_app_line_into_event`: the App-canonical line under the vault
/// envelope. Event fields win; `ledger_schema` is only defaulted.
pub fn merge_app_line_into_event(
    event: &Map<String, Value>,
    payload: &Map<String, Value>,
) -> Result<Map<String, Value>, OpsError> {
    let line_error = || OpsError::failed("agentmesh payload.line missing or invalid");
    let line_text = payload
        .get("line")
        .and_then(Value::as_str)
        .ok_or_else(line_error)?;
    let mut merged = match serde_json::from_str::<Value>(line_text) {
        Ok(Value::Object(object)) => object,
        _ => return Err(line_error()),
    };
    let null = Value::Null;
    if merged.get("result_type").unwrap_or(&null) != event.get("result_type").unwrap_or(&null) {
        return Err(OpsError::failed(
            "agentmesh payload result_type disagrees with vault event",
        ));
    }
    for (key, value) in event {
        merged.insert(key.clone(), value.clone());
    }
    if !merged.contains_key("ledger_schema") {
        merged.insert("ledger_schema".into(), json!(APP_INPUT_SCHEMA_VERSION));
    }
    Ok(merged)
}

// ---------------------------------------------------------------------------
// Frontmatter and body note
// ---------------------------------------------------------------------------

const MISSING_FRONTMATTER: &str = "missing YAML frontmatter";
const UNTERMINATED_FRONTMATTER: &str = "unterminated YAML frontmatter";

/// Validates the header of CRLF-normalized `text` and returns the index of the
/// closing `\n---\n`.
fn frontmatter_end(normalized: &str) -> Result<usize, OpsError> {
    if !normalized.starts_with("---\n") {
        return Err(OpsError::failed(MISSING_FRONTMATTER));
    }
    normalized[4..]
        .find("\n---\n")
        .map(|index| index + 4)
        .ok_or_else(|| OpsError::failed(UNTERMINATED_FRONTMATTER))
}

/// `parse_frontmatter`: the flat `key: value` scalars, raw values trimmed.
pub fn parse_frontmatter(text: &str) -> Result<Map<String, Value>, OpsError> {
    let normalized = normalize_newlines(text);
    let end = frontmatter_end(&normalized)?;
    let mut data = Map::new();
    for line in py_splitlines(&normalized[4..end]) {
        if py_strip(line).is_empty() || py_lstrip(line).starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        data.insert(py_strip(key).to_string(), json!(py_strip(raw)));
    }
    Ok(data)
}

/// `update_frontmatter_scalars`. `updates` keeps its order.
pub fn update_frontmatter_scalars(
    text: &str,
    updates: &[(String, String)],
) -> Result<String, OpsError> {
    let normalized = normalize_newlines(text);
    let end = frontmatter_end(&normalized)?;
    let mut remaining: Vec<(&str, &str)> = updates
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for line in py_splitlines(&normalized[4..end]) {
        let key = line.split_once(':').map(|(key, _)| py_strip(key));
        let position = key.and_then(|key| remaining.iter().position(|(k, _)| *k == key));
        match position {
            Some(index) => {
                let (key, value) = remaining.remove(index);
                out.push(format!("{key}: {value}"));
            }
            None => out.push(line.to_string()),
        }
    }
    for (key, value) in remaining {
        out.push(format!("{key}: {value}"));
    }
    Ok(format!(
        "---\n{}\n---\n{}",
        out.join("\n"),
        &normalized[end + "\n---\n".len()..]
    ))
}

/// `_append_body_note`. An existing note returns `text` unchanged, CRLF
/// included.
pub fn append_body_note(text: &str, note_line: &str) -> String {
    let normalized = normalize_newlines(text);
    if normalized.contains(note_line) {
        return text.to_string();
    }
    let marker = "## Notes";
    match normalized.find(marker) {
        Some(index) => {
            let after = index + marker.len();
            format!(
                "{}\n\n{}{}",
                &normalized[..after],
                note_line,
                &normalized[after..]
            )
        }
        None => format!("{}\n\n## Notes\n\n{}\n", py_rstrip(&normalized), note_line),
    }
}

/// The text transform of `patch_source_issue`. Returns `(changed, text)`; an
/// unchanged result carries the original text.
pub fn patch_source_issue(
    original: &str,
    result: &str,
    ts: &str,
    pr_url: Option<&str>,
    session_file: Option<&str>,
) -> Result<(bool, String), OpsError> {
    let metadata = parse_frontmatter(original)?;
    let work_owner = metadata
        .get("work_owner")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !["", "multica", "direct-session"].contains(&work_owner) {
        return Err(OpsError::failed(format!(
            "work_owner={} conflicts with direct-session stamping",
            py_repr(work_owner)
        )));
    }
    let updates = vec![
        ("work_owner".to_string(), "direct-session".to_string()),
        (
            "implementation_lane".to_string(),
            "direct-session".to_string(),
        ),
        ("direct_run_result".to_string(), result.to_string()),
        ("direct_run_at".to_string(), py_prefix(ts, 10).to_string()),
    ];
    let mut detail_parts = vec![format!("result={result}"), format!("at={ts}")];
    if let Some(session_file) = truthy(session_file) {
        detail_parts.push(format!("session={session_file}"));
    }
    if let Some(pr_url) = truthy(pr_url) {
        detail_parts.push(format!("pr={pr_url}"));
    }
    let note_line = format!("{NOTE_PREFIX} {}.", detail_parts.join("; "));
    let text = update_frontmatter_scalars(original, &updates)?;
    let text = append_body_note(&text, &note_line);
    if text == original {
        return Ok((false, original.to_string()));
    }
    Ok((true, text))
}
