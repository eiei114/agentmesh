//! Deterministic Backlog Promoter snapshot v0 helpers ported from
//! `backlog_promoter_snapshot_common.py`.
//!
//! The crate never opens a file: the caller supplies the snapshot bytes or the
//! already-parsed value, and gets the normalised snapshot plus its hash
//! metadata back. Canonical bytes follow Python's
//! `json.dumps(ensure_ascii=False, sort_keys=True, separators=(",", ":"),
//! allow_nan=False)`, so `content_hash` matches the digest
//! `agentmesh_shadow_precedence.py` compares for `snapshot_identity_mismatch`.

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// Snapshot schema identifier written to `snapshot_schema_version`.
pub const SNAPSHOT_SCHEMA_VERSION: &str = "backlog-promoter-snapshot.v0";
/// Controller name every snapshot v0 document must carry.
pub const SNAPSHOT_CONTROLLER: &str = "backlog_promoter";
/// Default `limits.max_issues`.
pub const DEFAULT_MAX_ISSUES: i64 = 200;
/// Default `limits.max_bytes`.
pub const DEFAULT_MAX_BYTES: i64 = 2_000_000;
/// Hard upper bound for `limits.max_issues`.
pub const HARD_MAX_ISSUES: i64 = 5_000;
/// Hard upper bound for `limits.max_bytes` (50 MiB).
pub const HARD_MAX_BYTES: i64 = 50 * 1024 * 1024;

const REQUIRED_FIELDS: [&str; 13] = [
    "captured_at_utc",
    "captured_at_jst",
    "now_jst",
    "limits",
    "managed_projects",
    "schedule_inventory",
    "issues",
    "dependency_status_by_id",
    "issue_run_presence",
    "evidence_preflight_by_issue_id",
    "scan_metrics",
    "warnings",
    "error",
];

fn failed(message: impl Into<String>) -> OpsError {
    OpsError::failed(message)
}

// ---------------------------------------------------------------------------
// Python value spelling
// ---------------------------------------------------------------------------

fn py_whitespace(ch: char) -> bool {
    // Python's str.strip also strips the ASCII information separators.
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_whitespace)
}

fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64().is_none_or(|value| value == 0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}

/// Python `str(value)`.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python `repr(value)` for the scalar and container shapes a snapshot carries.
///
/// Object members follow this crate's sorted key order; Python follows the
/// producer's insertion order, which differs only when a message embeds a
/// multi-key object written out of key order.
fn py_repr(value: &Value) -> String {
    match value {
        Value::String(text) => py_quote(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(key, item)| format!("{}: {}", py_quote(key), py_repr(item)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => py_str(other),
    }
}

/// Python `repr(str)`: single quotes unless that needs escaping and `"` does not.
fn py_quote(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\'' if quote == '\'' => out.push_str("\\'"),
            '"' if quote == '"' => out.push_str("\\\""),
            ch if (ch as u32) < 0x20 || ('\u{7f}'..='\u{a0}').contains(&ch) => {
                out.push_str(&format!("\\x{:02x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

/// Python `str(value or "")`.
fn py_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if !is_falsy(value) => py_str(value),
        _ => String::new(),
    }
}

/// Python `int(value)` for the JSON shapes `limits` can carry.
fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|value| i64::try_from(value).ok()))
            .or_else(|| number.as_f64().map(|value| value.trunc() as i64)),
        Value::String(text) => py_int_from_text(text),
        _ => None,
    }
}

fn py_int_from_text(text: &str) -> Option<i64> {
    let trimmed = py_strip(text);
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    let mut previous_was_digit = false;
    for ch in digits.chars() {
        if ch == '_' {
            // Python allows single underscores between digits only.
            if !previous_was_digit {
                return None;
            }
            previous_was_digit = false;
            continue;
        }
        let digit = ch.to_digit(10)?;
        value = value.checked_mul(10)?.checked_add(i64::from(digit))?;
        previous_was_digit = true;
    }
    if !previous_was_digit {
        return None;
    }
    Some(if negative { -value } else { value })
}

// ---------------------------------------------------------------------------
// Canonical bytes and hashing
// ---------------------------------------------------------------------------

fn sort_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                sorted.insert(key.clone(), sort_keys(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_keys).collect()),
        other => other.clone(),
    }
}

/// Deterministic UTF-8 JSON bytes matching Python `canonical_json_bytes`.
#[must_use]
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(&sort_keys(value)).expect("canonical JSON serialisation cannot fail")
}

/// The canonical payload as text; it is always valid UTF-8 by construction.
#[must_use]
pub fn canonical_json_text(value: &Value) -> String {
    String::from_utf8(canonical_json_bytes(value)).expect("canonical JSON is UTF-8")
}

/// Lowercase SHA-256 hex digest of the supplied bytes.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// `content_hash`: SHA-256 of the canonical snapshot bytes.
#[must_use]
pub fn content_hash(snapshot: &Value) -> String {
    sha256_hex(&canonical_json_bytes(snapshot))
}

/// `raw_file_hash` as a pure hash over the bytes the caller read.
#[must_use]
pub fn raw_file_hash(data: &[u8]) -> String {
    sha256_hex(data)
}

// ---------------------------------------------------------------------------
// Ordering, limits and skeleton
// ---------------------------------------------------------------------------

fn issue_key(issue: &Value) -> (String, String, String) {
    (
        py_or_empty(issue.get("status")),
        py_or_empty(issue.get("identifier")),
        py_or_empty(issue.get("id")),
    )
}

/// `sort_issues`: stable sort by (status, identifier, id).
#[must_use]
pub fn sort_issues(issues: &[Value]) -> Vec<Value> {
    let mut sorted = issues.to_vec();
    sorted.sort_by_key(issue_key);
    sorted
}

/// `sort_managed_projects`: stable sort by `project_key`.
#[must_use]
pub fn sort_managed_projects(projects: &[Value]) -> Vec<Value> {
    let mut sorted = projects.to_vec();
    sorted.sort_by(|left, right| {
        py_or_empty(left.get("project_key")).cmp(&py_or_empty(right.get("project_key")))
    });
    sorted
}

fn empty_limits_map(max_issues: i64, max_bytes: i64) -> Map<String, Value> {
    match empty_limits(max_issues, max_bytes) {
        Value::Object(map) => map,
        _ => unreachable!("empty_limits always returns an object"),
    }
}

/// `empty_limits`: the five-field limits block with no truncation recorded.
#[must_use]
pub fn empty_limits(max_issues: i64, max_bytes: i64) -> Value {
    json!({
        "max_issues": max_issues,
        "max_bytes": max_bytes,
        "issues_truncated": false,
        "bytes_truncated": false,
        "truncation_reason": null,
    })
}

/// `build_snapshot_skeleton`: an empty snapshot v0 document with no inventory.
#[must_use]
pub fn build_snapshot_skeleton(
    captured_at_utc: &str,
    captured_at_jst: &str,
    now_jst: &str,
    max_issues: i64,
    max_bytes: i64,
) -> Value {
    json!({
        "snapshot_schema_version": SNAPSHOT_SCHEMA_VERSION,
        "controller": SNAPSHOT_CONTROLLER,
        "captured_at_utc": captured_at_utc,
        "captured_at_jst": captured_at_jst,
        "now_jst": now_jst,
        "limits": empty_limits(max_issues, max_bytes),
        "managed_projects": [],
        "schedule_inventory": [],
        "issues": [],
        "dependency_status_by_id": {},
        "issue_run_presence": {},
        "evidence_preflight_by_issue_id": {},
        "scan_metrics": {},
        "warnings": [],
        "error": null,
    })
}

/// `limits or empty_limits()`: a falsy block falls back to the defaults.
fn limit_map(value: Option<&Value>) -> Result<Map<String, Value>, OpsError> {
    match value {
        Some(Value::Object(map)) if !map.is_empty() => Ok(map.clone()),
        None | Some(Value::Null) => Ok(empty_limits_map(DEFAULT_MAX_ISSUES, DEFAULT_MAX_BYTES)),
        Some(other) if is_falsy(other) => {
            Ok(empty_limits_map(DEFAULT_MAX_ISSUES, DEFAULT_MAX_BYTES))
        }
        Some(_) => Err(failed("limits must be an object")),
    }
}

fn limit_value(value: Option<&Value>, default: i64, field: &str) -> Result<i64, OpsError> {
    match value {
        Some(value) if !is_falsy(value) => py_int(value).ok_or_else(|| {
            failed(format!(
                "limits.{field} is not an integer: {}",
                py_repr(value)
            ))
        }),
        _ => Ok(default),
    }
}

/// Rows a helper would iterate: a non-array surface supplies no rows, matching
/// Python's `for row in (value or [])` for the shapes a snapshot can carry.
fn rows(value: Option<&Value>, field: &str) -> Result<Vec<Value>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(Value::String(_) | Value::Object(_)) => Ok(Vec::new()),
        Some(other) if is_falsy(other) => Ok(Vec::new()),
        Some(_) => Err(failed(format!("{field} must be an array"))),
    }
}

/// `apply_issue_limits`: clamp issues, sort both inventories and record why.
pub fn apply_issue_limits(snapshot: &Value) -> Result<Value, OpsError> {
    let Some(original) = snapshot.as_object() else {
        return Err(failed("snapshot must be an object"));
    };
    let mut out = original.clone();
    let mut limits = limit_map(original.get("limits"))?;
    let max_issues = limit_value(limits.get("max_issues"), DEFAULT_MAX_ISSUES, "max_issues")?;
    let max_bytes = limit_value(limits.get("max_bytes"), DEFAULT_MAX_BYTES, "max_bytes")?;
    if !(1..=HARD_MAX_ISSUES).contains(&max_issues) {
        return Err(failed(format!(
            "limits.max_issues out of bounds: {max_issues}"
        )));
    }
    if !(1024..=HARD_MAX_BYTES).contains(&max_bytes) {
        return Err(failed(format!(
            "limits.max_bytes out of bounds: {max_bytes}"
        )));
    }
    let max_issues = usize::try_from(max_issues).expect("bounds checked");
    let max_bytes = usize::try_from(max_bytes).expect("bounds checked");

    let mut issues = sort_issues(
        &rows(original.get("issues"), "issues")?
            .into_iter()
            .filter(Value::is_object)
            .collect::<Vec<_>>(),
    );
    let mut truncated_reason = None;
    let mut issues_truncated = false;
    if issues.len() > max_issues {
        issues.truncate(max_issues);
        issues_truncated = true;
        truncated_reason = Some("max_issues".to_owned());
    }
    out.insert("issues".to_owned(), Value::Array(issues));
    out.insert(
        "managed_projects".to_owned(),
        Value::Array(sort_managed_projects(
            &rows(original.get("managed_projects"), "managed_projects")?
                .into_iter()
                .filter(Value::is_object)
                .collect::<Vec<_>>(),
        )),
    );
    limits.insert("issues_truncated".to_owned(), Value::Bool(issues_truncated));

    // The byte cap measures the payload before the truncation flags are set.
    let payload = canonical_json_bytes(&Value::Object(out.clone()));
    let mut bytes_truncated = false;
    if payload.len() > max_bytes {
        bytes_truncated = true;
        truncated_reason = Some(match truncated_reason {
            None => "max_bytes".to_owned(),
            Some(reason) => format!("{reason}+max_bytes"),
        });
    }
    limits.insert("bytes_truncated".to_owned(), Value::Bool(bytes_truncated));
    limits.insert(
        "truncation_reason".to_owned(),
        truncated_reason.map_or(Value::Null, Value::String),
    );
    limits.insert("max_issues".to_owned(), json!(max_issues));
    limits.insert("max_bytes".to_owned(), json!(max_bytes));
    out.insert("limits".to_owned(), Value::Object(limits));
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// `validate_snapshot`: reject anything the selectors must not treat as authority.
///
/// Returns the snapshot unchanged when it is usable.
pub fn validate_snapshot(
    snapshot: &Value,
    allow_error: bool,
    allow_truncated: bool,
) -> Result<Value, OpsError> {
    let Some(root) = snapshot.as_object() else {
        return Err(failed("snapshot root must be an object"));
    };
    let version = root.get("snapshot_schema_version").unwrap_or(&Value::Null);
    if version.as_str() != Some(SNAPSHOT_SCHEMA_VERSION) {
        return Err(failed(format!(
            "unsupported snapshot_schema_version: {}",
            py_repr(version)
        )));
    }
    let controller = root.get("controller").unwrap_or(&Value::Null);
    if controller.as_str() != Some(SNAPSHOT_CONTROLLER) {
        return Err(failed(format!(
            "unsupported controller: {}",
            py_repr(controller)
        )));
    }
    for field in REQUIRED_FIELDS {
        if !root.contains_key(field) {
            return Err(failed(format!("missing required field: {field}")));
        }
    }
    let now = root.get("now_jst").unwrap_or(&Value::Null);
    let now_text = if is_falsy(now) {
        String::new()
    } else {
        py_str(now)
    };
    if py_strip(&now_text).is_empty() {
        return Err(failed("now_jst is empty"));
    }
    let issues = root.get("issues").unwrap_or(&Value::Null);
    let Some(issues) = issues.as_array() else {
        return Err(failed("issues must be an array"));
    };
    let Some(limits) = root.get("limits").and_then(Value::as_object) else {
        return Err(failed("limits must be an object"));
    };
    let error = root.get("error").unwrap_or(&Value::Null);
    if !error.is_null() {
        if !allow_error {
            return Err(failed(format!("snapshot error present: {}", py_str(error))));
        }
        let shaped = error
            .as_object()
            .is_some_and(|map| map.contains_key("code") && map.contains_key("message"));
        if !shaped {
            return Err(failed("error must be null or {code,message}"));
        }
    }
    if !allow_truncated {
        let truncated = limits
            .get("issues_truncated")
            .is_some_and(|flag| !is_falsy(flag))
            || limits
                .get("bytes_truncated")
                .is_some_and(|flag| !is_falsy(flag));
        if truncated {
            let reason = limits.get("truncation_reason").unwrap_or(&Value::Null);
            return Err(failed(format!(
                "truncated snapshot cannot be used for selection: {}",
                py_str(reason)
            )));
        }
    }
    for issue in issues {
        let Some(issue) = issue.as_object() else {
            return Err(failed("issue entries must be objects"));
        };
        if py_strip(&py_or_empty(issue.get("id"))).is_empty() {
            return Err(failed("issue.id is required"));
        }
        if py_strip(&py_or_empty(issue.get("status"))).is_empty() {
            return Err(failed("issue.status is required"));
        }
    }
    Ok(snapshot.clone())
}

// ---------------------------------------------------------------------------
// Load / write as pure functions
// ---------------------------------------------------------------------------

/// A normalised snapshot together with the hash metadata a run context records.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSnapshot {
    /// The re-canonicalised, limits-applied snapshot.
    pub snapshot: Value,
    /// `consumed_snapshot_hash`, its mode, the raw digest and echo fields.
    pub hash_meta: Value,
}

/// A canonical payload the caller writes, plus its snapshot and hash metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalSnapshot {
    /// The re-canonicalised, limits-applied snapshot.
    pub snapshot: Value,
    /// Canonical bytes plus the trailing newline the producer writes.
    pub payload: String,
    /// `consumed_snapshot_hash`, its mode, the raw digest and echo fields.
    pub hash_meta: Value,
}

fn hash_meta(snapshot: &Value, raw_file_sha256: String, snapshot_path: &str) -> Value {
    json!({
        "consumed_snapshot_hash": content_hash(snapshot),
        "consumed_snapshot_hash_mode": "content",
        "raw_file_sha256": raw_file_sha256,
        "snapshot_path": snapshot_path,
        "snapshot_schema_version": SNAPSHOT_SCHEMA_VERSION,
    })
}

/// `load_snapshot_file` over caller-supplied bytes.
///
/// The crate never opens `snapshot_path`; that value is echoed verbatim into
/// `hash_meta`, and `raw_file_sha256` is the digest of the bytes passed in.
pub fn load_snapshot_file(
    raw: &[u8],
    snapshot_path: &str,
    allow_error: bool,
    allow_truncated: bool,
) -> Result<LoadedSnapshot, OpsError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| failed("invalid snapshot JSON: input is not UTF-8"))?;
    let parsed: Value = serde_json::from_str(text)
        .map_err(|err| failed(format!("invalid snapshot JSON: {err}")))?;
    if !parsed.is_object() {
        return Err(failed("snapshot JSON root must be an object"));
    }
    let snapshot = apply_issue_limits(&parsed)?;
    validate_snapshot(&snapshot, allow_error, allow_truncated)?;
    let hash_meta = hash_meta(&snapshot, sha256_hex(raw), snapshot_path);
    Ok(LoadedSnapshot {
        snapshot,
        hash_meta,
    })
}

/// `write_canonical_snapshot` returning the payload instead of writing it.
///
/// Producers write with `allow_error` and `allow_truncated`, so a diagnostic
/// capture can still be persisted; selection re-validates what it loads.
pub fn write_canonical_snapshot(
    snapshot: &Value,
    snapshot_path: &str,
) -> Result<CanonicalSnapshot, OpsError> {
    let snapshot = apply_issue_limits(snapshot)?;
    validate_snapshot(&snapshot, true, true)?;
    let payload = format!("{}\n", canonical_json_text(&snapshot));
    let hash_meta = hash_meta(&snapshot, sha256_hex(payload.as_bytes()), snapshot_path);
    Ok(CanonicalSnapshot {
        snapshot,
        payload,
        hash_meta,
    })
}

// ---------------------------------------------------------------------------
// Selector predicates
// ---------------------------------------------------------------------------

fn presence_entries(snapshot: &Value) -> Result<Option<&Map<String, Value>>, OpsError> {
    match snapshot.get("issue_run_presence") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) if map.is_empty() => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(other) if is_falsy(other) => Ok(None),
        Some(_) => Err(failed("issue_run_presence must be an object")),
    }
}

fn count(value: Option<&Value>, field: &str) -> Result<i64, OpsError> {
    match value {
        Some(value) if !is_falsy(value) => py_int(value).ok_or_else(|| {
            failed(format!(
                "issue_run_presence.{field} is not an integer: {}",
                py_repr(value)
            ))
        }),
        _ => Ok(0),
    }
}

/// `issue_has_running_run` for one issue key.
pub fn issue_has_running_run(snapshot: &Value, issue_key: &str) -> Result<bool, OpsError> {
    let entry = presence_entries(snapshot)?.and_then(|map| map.get(issue_key));
    let empty = Value::Object(Map::new());
    let entry = match entry {
        Some(entry) if !is_falsy(entry) => entry,
        _ => &empty,
    };
    let Some(entry) = entry.as_object() else {
        return Err(failed("issue_run_presence entry must be an object"));
    };
    if let Some(flag) = entry.get("has_active_or_queued_run") {
        return Ok(!is_falsy(flag));
    }
    let active = count(entry.get("active_run_count"), "active_run_count")?;
    let queued = count(entry.get("queued_run_count"), "queued_run_count")?;
    Ok(active != 0 || queued != 0)
}

/// `evidence_for_issue`: the frozen preflight row, or `null`.
pub fn evidence_for_issue(snapshot: &Value, issue_id: &str) -> Result<Value, OpsError> {
    let map = match snapshot.get("evidence_preflight_by_issue_id") {
        None | Some(Value::Null) => return Ok(Value::Null),
        Some(Value::Object(map)) if map.is_empty() => return Ok(Value::Null),
        Some(Value::Object(map)) => map,
        Some(other) if is_falsy(other) => return Ok(Value::Null),
        Some(_) => return Err(failed("evidence_preflight_by_issue_id must be an object")),
    };
    Ok(match map.get(issue_id) {
        Some(row) if row.is_object() => row.clone(),
        _ => Value::Null,
    })
}

// ---------------------------------------------------------------------------
// stdio request handling
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    CanonicalJsonBytes {
        value: Value,
    },
    Sha256Hex {
        data: String,
    },
    ContentHash {
        snapshot: Value,
    },
    RawFileHash {
        data: String,
    },
    SortIssues {
        issues: Vec<Map<String, Value>>,
    },
    SortManagedProjects {
        projects: Vec<Map<String, Value>>,
    },
    EmptyLimits {
        #[serde(default)]
        max_issues: Option<i64>,
        #[serde(default)]
        max_bytes: Option<i64>,
    },
    BuildSnapshotSkeleton {
        captured_at_utc: String,
        captured_at_jst: String,
        now_jst: String,
        #[serde(default)]
        max_issues: Option<i64>,
        #[serde(default)]
        max_bytes: Option<i64>,
    },
    ApplyIssueLimits {
        snapshot: Value,
    },
    ValidateSnapshot {
        snapshot: Value,
        #[serde(default)]
        allow_error: bool,
        #[serde(default)]
        allow_truncated: bool,
    },
    LoadSnapshotFile {
        data: String,
        snapshot_path: String,
        #[serde(default)]
        allow_error: bool,
        #[serde(default)]
        allow_truncated: bool,
    },
    WriteCanonicalSnapshot {
        snapshot: Value,
        snapshot_path: String,
    },
    IssueHasRunningRun {
        snapshot: Value,
        issue_key: String,
    },
    EvidenceForIssue {
        snapshot: Value,
        issue_id: String,
    },
}

/// Handle one request document. See the crate README for the operation table.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid snapshot operation or arguments"))?;
    Ok(match request {
        Request::CanonicalJsonBytes { value } => Value::String(canonical_json_text(&value)),
        Request::Sha256Hex { data } => Value::String(sha256_hex(data.as_bytes())),
        Request::ContentHash { snapshot } => Value::String(content_hash(&snapshot)),
        Request::RawFileHash { data } => Value::String(raw_file_hash(data.as_bytes())),
        Request::SortIssues { issues } => {
            let issues: Vec<Value> = issues.into_iter().map(Value::Object).collect();
            Value::Array(sort_issues(&issues))
        }
        Request::SortManagedProjects { projects } => {
            let projects: Vec<Value> = projects.into_iter().map(Value::Object).collect();
            Value::Array(sort_managed_projects(&projects))
        }
        Request::EmptyLimits {
            max_issues,
            max_bytes,
        } => empty_limits(
            max_issues.unwrap_or(DEFAULT_MAX_ISSUES),
            max_bytes.unwrap_or(DEFAULT_MAX_BYTES),
        ),
        Request::BuildSnapshotSkeleton {
            captured_at_utc,
            captured_at_jst,
            now_jst,
            max_issues,
            max_bytes,
        } => build_snapshot_skeleton(
            &captured_at_utc,
            &captured_at_jst,
            &now_jst,
            max_issues.unwrap_or(DEFAULT_MAX_ISSUES),
            max_bytes.unwrap_or(DEFAULT_MAX_BYTES),
        ),
        Request::ApplyIssueLimits { snapshot } => apply_issue_limits(&snapshot)?,
        Request::ValidateSnapshot {
            snapshot,
            allow_error,
            allow_truncated,
        } => validate_snapshot(&snapshot, allow_error, allow_truncated)?,
        Request::LoadSnapshotFile {
            data,
            snapshot_path,
            allow_error,
            allow_truncated,
        } => {
            let loaded = load_snapshot_file(
                data.as_bytes(),
                &snapshot_path,
                allow_error,
                allow_truncated,
            )?;
            json!({ "snapshot": loaded.snapshot, "hash_meta": loaded.hash_meta })
        }
        Request::WriteCanonicalSnapshot {
            snapshot,
            snapshot_path,
        } => {
            let written = write_canonical_snapshot(&snapshot, &snapshot_path)?;
            json!({
                "snapshot": written.snapshot,
                "payload": written.payload,
                "hash_meta": written.hash_meta,
            })
        }
        Request::IssueHasRunningRun {
            snapshot,
            issue_key,
        } => json!(issue_has_running_run(&snapshot, &issue_key)?),
        Request::EvidenceForIssue { snapshot, issue_id } => {
            evidence_for_issue(&snapshot, &issue_id)?
        }
    })
}
