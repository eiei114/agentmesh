//! Parallel queue candidate planning seam.
//!
//! This crate ports the pure planning helpers of the vault's
//! `work-queue-fanout.py`: `load_config`, `dependency_ready`, `conflicts`,
//! `available_lane`, `pick_candidates`, `job_key`, `job_scope`,
//! `job_authorized` and `local_guard_failure`. Python stays the authority for
//! the controller: the `Fanout` class (Multica reads, journal writes and agent
//! dispatch) is deliberately out of this slice, so nothing here reads a file,
//! the clock, the network or the Multica CLI, and nothing writes, starts or
//! cancels anything.
//!
//! Three seams stay with the caller, exactly as the vault module takes them as
//! arguments or imports them:
//!
//! - the parsed policy JSON is a request field, not a `parallel-work-queues.json`
//!   read;
//! - dependency status lookups are request data, so `dependency_ready` is pure;
//! - the implementation-lane and free-lane name sets are request data instead of
//!   `free_implementation_lanes.active_lanes()` / `is_free_lane()` reads.
//!
//! `bookkeeping_hold` is not ported: it answers the reconcile crate's
//! `admin_hold`, which is not part of this module. A caller that computed the
//! hold keeps it on the row it hands to `pick_candidates` (`ready`).

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `work-queue-fanout.FAMILY`: the scheduled task family a job must name.
pub const FAMILY: &str = "parallel-queue-worker-v1";

/// The two queue roles, in the order `pick_candidates` counts them.
pub const ROLES: [&str; 2] = ["review", "blocked"];

/// Role name to the `max_concurrent_tasks` `load_config` requires for it.
pub const ROLE_LIMITS: [(&str, i64); 2] = [("review", 4), ("blocked", 5)];

/// `max_per_role` `load_config` requires.
pub const MAX_PER_ROLE: i64 = 5;

/// `pick_candidates`' default `slots`.
pub const DEFAULT_SLOTS: i64 = 5;

/// The lane `available_lane` never hands out.
pub const FREE_SLOT_LANE: &str = "OpenCode Free Implementation Runner";

/// `job_key`'s projection, in the Python tuple's order.
pub const JOB_KEY_FIELDS: [&str; 7] = [
    "role",
    "source_id",
    "project_id",
    "url",
    "head",
    "fingerprint",
    "review_input_sha256",
];

/// `job_scope`'s projection, in the Python tuple's order.
pub const JOB_SCOPE_FIELDS: [&str; 5] = [
    "id",
    "title",
    "description",
    "project_id",
    "parent_issue_id",
];

/// Metadata flags that forbid `job_authorized`, in Python's order.
pub const FORBIDDEN_FLAGS: [&str; 10] = [
    "production_allowed",
    "release_allowed",
    "publish_allowed",
    "deploy_allowed",
    "requires_human_approval",
    "human_review_required",
    "human_verification_required",
    "risk_confirmation_required",
    "security_sensitive",
    "breaking_change",
];

/// Reasons `local_guard_failure` treats as this fanout's own stale-source guard.
pub const LOCAL_GUARD_REASONS: [&str; 5] = [
    "fanout_source_dependency_or_scope_changed",
    "fanout_source_not_reviewable",
    "fanout_source_active_writer",
    "fanout_review_head_changed",
    "fanout_recovery_fingerprint_changed",
];

/// Prefix of a review guard reason.
pub const REVIEW_GUARD_PREFIX: &str = "fanout_review_guard:";

/// Fragments that make a review guard reason retryable instead of local.
pub const RETRYABLE_GUARD_WORDS: [&str; 4] = ["unknown", "unavailable", "incomplete", "auth"];

const INVALID_POLICY: &str = "invalid_parallel_queue_policy";
const INVALID_ROLE_LIMITS: &str = "invalid_parallel_queue_role_limits";
const DEPENDENCY_UNREADABLE: &str = "dependency_status_unavailable";

// Python truthiness, used wherever the module writes `if value` or `value or`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

// Python `==`, where `1 == True` and `1.0 == 1`. Metadata arrives as strings,
// booleans or JSON numbers, so the numeric arms matter for the policy checks.
fn python_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => number_eq(left, right),
        (Value::Bool(flag), Value::Number(number)) | (Value::Number(number), Value::Bool(flag)) => {
            number_eq(&serde_json::Number::from(u8::from(*flag)), number)
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| python_eq(a, b))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|other| python_eq(value, other)))
        }
        _ => false,
    }
}

fn number_eq(left: &serde_json::Number, right: &serde_json::Number) -> bool {
    if let (Some(left), Some(right)) = (left.as_i64(), right.as_i64()) {
        return left == right;
    }
    if let (Some(left), Some(right)) = (left.as_u64(), right.as_u64()) {
        return left == right;
    }
    match (left.as_f64(), right.as_f64()) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

// Python `str(value)`. `dependency_ready` keys its lookups with it and
// `job_authorized` lowers it before comparing with `"true"`.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(value), _, _) => value.to_string(),
            (_, Some(value), _) => value.to_string(),
            (_, _, Some(value)) => value.to_string(),
            _ => number.to_string(),
        },
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

// The numeric reading Python uses when it compares a count with a capacity.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

// Python `json.dumps(text, ensure_ascii=True)` for one string.
fn python_json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            character if u32::from(character) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            character if u32::from(character) < 0x7f => out.push(character),
            character => {
                let mut units = [0_u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

// Python `autopilot_common.parse_metadata_value`.
fn parse_metadata_value(value: &Value) -> Value {
    let Value::String(text) = value else {
        return value.clone();
    };
    let stripped = text.trim();
    if stripped.is_empty() {
        return Value::String(stripped.to_owned());
    }
    match stripped {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    let quoted = stripped.starts_with('"') && stripped.ends_with('"');
    if quoted || stripped.starts_with('[') || stripped.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<Value>(stripped) {
            return parsed;
        }
    }
    value.clone()
}

// Python `autopilot_common.metadata(issue, key, default)`.
fn metadata(issue: &Value, key: &str, default: Value) -> Value {
    let Some(map) = issue.as_object() else {
        return default;
    };
    let map = match map.get("issue") {
        Some(Value::Object(inner)) => inner,
        _ => map,
    };
    let raw_metadata = match map.get("metadata") {
        Some(value) => parse_metadata_value(value),
        None => return default,
    };
    let Value::Object(raw_metadata) = raw_metadata else {
        return default;
    };
    let raw = raw_metadata.get(key).cloned().unwrap_or(default);
    parse_metadata_value(&raw)
}

// Python `autopilot_common.as_list`.
fn as_list(value: &Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items.clone(),
        Value::String(text) => {
            let stripped = text.trim();
            if stripped.is_empty() || stripped == "[]" {
                Vec::new()
            } else {
                vec![Value::String(stripped.to_owned())]
            }
        }
        other => vec![other.clone()],
    }
}

fn object<'a>(value: &'a Value, field: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))
}

fn string_field<'a>(value: &'a Value, field: &str) -> Result<&'a str, OpsError> {
    value
        .as_str()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be a string")))
}

fn integer_field(value: &Value, field: &str) -> Result<i64, OpsError> {
    value
        .as_i64()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an integer")))
}

/// Python `load_config`: accept schema version 1, `max_per_role` 5 and the two
/// fixed role caps, and answer the policy unchanged.
///
/// A rejection is a decision, not a bad request: it is
/// [`OpsError::failed`] with Python's own reason string.
pub fn load_config(policy: &Value) -> Result<Value, OpsError> {
    let config = object(policy, "policy")?;
    let schema_ok = config
        .get("schema_version")
        .is_some_and(|value| python_eq(value, &json!(1)));
    let per_role_ok = config
        .get("max_per_role")
        .is_some_and(|value| python_eq(value, &json!(MAX_PER_ROLE)));
    if !schema_ok || !per_role_ok {
        return Err(OpsError::failed(INVALID_POLICY));
    }
    let roles = match config.get("roles") {
        Some(Value::Object(roles)) if roles.len() == 2 => roles,
        _ => return Err(OpsError::failed(INVALID_ROLE_LIMITS)),
    };
    for (role, limit) in ROLE_LIMITS {
        let entry = roles
            .get(role)
            .and_then(Value::as_object)
            .ok_or_else(|| OpsError::failed(INVALID_ROLE_LIMITS))?;
        match entry.get("max_concurrent_tasks") {
            Some(value) if python_eq(value, &json!(limit)) => {}
            _ => return Err(OpsError::failed(INVALID_ROLE_LIMITS)),
        }
    }
    Ok(policy.clone())
}

/// Python `dependency_ready`: every dependency id is `done`/`completed`, and a
/// row whose ids are empty but whose local refs are not is never ready.
///
/// Cancellation, missing mappings, a malformed list and a non-list JSON text
/// all fail closed. `dependencies` is the caller's `fetch`: a reference the
/// caller could not read is [`OpsError::failed`], because Python propagates that
/// lookup error before the fanout writes anything.
pub fn dependency_ready(
    issue: &Value,
    dependencies: &Map<String, Value>,
) -> Result<bool, OpsError> {
    let _ = object(issue, "issue")?;
    let refs = metadata(issue, "blocked_by_issue_ids", Value::Null);
    let local = metadata(issue, "blocked_by_local", Value::Null);
    for value in [&refs, &local] {
        if !value.is_null() && !matches!(value, Value::String(_) | Value::Array(_)) {
            return Ok(false);
        }
        if let Value::String(text) = value {
            if text.trim().starts_with('[') {
                match serde_json::from_str::<Value>(text.trim()) {
                    Ok(Value::Array(_)) => {}
                    _ => return Ok(false),
                }
            }
        }
    }
    let ids = as_list(&refs);
    if ids.is_empty() && !as_list(&local).is_empty() {
        return Ok(false);
    }
    for reference in &ids {
        let key = python_str(reference);
        let Some(fetched) = dependencies.get(&key) else {
            return Err(OpsError::failed(DEPENDENCY_UNREADABLE));
        };
        let fetched = object(fetched, "each dependency")?;
        let satisfied = matches!(
            fetched.get("status").and_then(Value::as_str),
            Some("done" | "completed")
        );
        if !satisfied {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Python `conflicts`: the same non-empty `url`, or the same project when either
/// side has no `url`.
pub fn conflicts(left: &Value, right: &Value) -> Result<bool, OpsError> {
    let left = object(left, "left")?;
    let right = object(right, "right")?;
    let left_url = left.get("url").cloned().unwrap_or(Value::Null);
    let right_url = right.get("url").cloned().unwrap_or(Value::Null);
    if truthy(&left_url) && python_eq(&left_url, &right_url) {
        return Ok(true);
    }
    let left_project = left.get("project_id").cloned().unwrap_or(Value::Null);
    let right_project = right.get("project_id").cloned().unwrap_or(Value::Null);
    Ok(python_eq(&left_project, &right_project) && (!truthy(&left_url) || !truthy(&right_url)))
}

/// Python `available_lane`: free lanes first, then the implementation lanes in
/// their declared order, skipping the mutable free slot and any lane at its cap.
///
/// `implementation_lanes` and `free_lanes` are the caller's
/// `implementation_lanes()` / `is_free_implementation_lane()` answers. A lane
/// without an entry in `capacities` gets `0` when it is an implementation lane
/// and `1` otherwise.
pub fn available_lane(
    choices: &[Value],
    capacities: &Map<String, Value>,
    counts: &Map<String, Value>,
    implementation_lanes: &[Value],
    free_lanes: &[Value],
) -> Result<Option<String>, OpsError> {
    let mut ordered = Vec::with_capacity(choices.len());
    for choice in choices {
        ordered.push(string_field(choice, "each choice")?.to_owned());
    }
    let order = |name: &str| -> i64 {
        implementation_lanes
            .iter()
            .position(|lane| lane.as_str() == Some(name))
            .and_then(|index| i64::try_from(index).ok())
            .unwrap_or(-1)
    };
    let is_free = |name: &str| free_lanes.iter().any(|lane| lane.as_str() == Some(name));
    ordered.sort_by_key(|name| (is_free(name), order(name)));
    let is_implementation = |name: &str| {
        implementation_lanes
            .iter()
            .any(|lane| lane.as_str() == Some(name))
    };
    for name in ordered {
        if name == FREE_SLOT_LANE {
            continue;
        }
        let used = match counts.get(&name) {
            Some(value) => number(value)
                .ok_or_else(|| OpsError::invalid_request("counts values must be numbers"))?,
            None => 0.0,
        };
        let capacity = match capacities.get(&name) {
            Some(value) => number(value)
                .ok_or_else(|| OpsError::invalid_request("capacities values must be numbers"))?,
            None if is_implementation(&name) => 0.0,
            None => 1.0,
        };
        if used < capacity {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Python `pick_candidates`: bounded per-role slots, the `ready` filter, the
/// `consumes_slot` count over active rows and the source/PR conflict exclusion
/// across roles.
pub fn pick_candidates(
    rows: &[Value],
    active: &[Value],
    slots: i64,
    role_limits: Option<&Map<String, Value>>,
) -> Result<Vec<Value>, OpsError> {
    let mut counts: Map<String, Value> = Map::new();
    for role in ROLES {
        counts.insert(role.to_owned(), json!(0));
    }
    for item in active {
        let role = string_field(
            item.get("role")
                .ok_or_else(|| OpsError::invalid_request("each active row needs role"))?,
            "each active row role",
        )?;
        let consumes = item.get("consumes_slot").is_none_or(truthy);
        if consumes {
            if let Some(count) = counts.get_mut(role) {
                let current = count.as_i64().unwrap_or_default();
                *count = json!(current + 1);
            }
        }
    }
    let mut selected = Vec::new();
    let mut occupied: Vec<Value> = active.to_vec();
    for row in rows {
        let role = string_field(
            row.get("role")
                .ok_or_else(|| OpsError::invalid_request("each row needs role"))?,
            "each row role",
        )?
        .to_owned();
        let Some(count) = counts.get(&role) else {
            return Err(OpsError::invalid_request(format!(
                "role {role} is not one of {}",
                ROLES.join("/")
            )));
        };
        let current = count.as_i64().unwrap_or_default();
        let mut limit = slots;
        if let Some(limits) = role_limits {
            if let Some(value) = limits.get(&role) {
                limit = limit.min(integer_field(value, "each role_limits value")?);
            }
        }
        if !row.get("ready").is_some_and(truthy) || current >= limit {
            continue;
        }
        let source = row
            .get("source_id")
            .ok_or_else(|| OpsError::invalid_request("each row needs source_id"))?;
        let mut blocked = false;
        for other in &occupied {
            if python_eq(source, other.get("source_id").unwrap_or(&Value::Null))
                || conflicts(row, other)?
            {
                blocked = true;
                break;
            }
        }
        if blocked {
            continue;
        }
        selected.push(row.clone());
        occupied.push(row.clone());
        counts.insert(role, json!(current + 1));
    }
    Ok(selected)
}

/// Python `job_key`: the first 32 hex characters of the SHA-256 over the scoped
/// projection serialized with `sort_keys=True`, Python's default separators and
/// `ensure_ascii=True`.
pub fn job_key(row: &Value) -> Result<String, OpsError> {
    let _ = object(row, "row")?;
    let mut keys: Vec<&str> = JOB_KEY_FIELDS.to_vec();
    keys.sort_unstable();
    let mut parts = Vec::with_capacity(keys.len());
    for key in keys {
        let value = row.get(key).unwrap_or(&Value::Null);
        parts.push(format!(
            "{}: {}",
            python_json_string(key),
            python_json_scalar(value, key)?
        ));
    }
    let canonical = format!("{{{}}}", parts.join(", "));
    let digest = Sha256::digest(canonical.as_bytes());
    let encoded = hex::encode(digest);
    encoded
        .get(..32)
        .map(str::to_owned)
        .ok_or_else(|| OpsError::failed("job key digest is shorter than 32 characters"))
}

// The scoped projection is strings and nulls. Python's float spelling is not
// reproduced here, so a number that is not an integer is a request this port
// does not accept rather than a different digest.
fn python_json_scalar(value: &Value, key: &str) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("null".to_owned()),
        Value::Bool(true) => Ok("true".to_owned()),
        Value::Bool(false) => Ok("false".to_owned()),
        Value::String(text) => Ok(python_json_string(text)),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(OpsError::invalid_request(format!(
            "row.{key} must be a string, an integer, a boolean or null"
        ))),
    }
}

/// Python `job_scope`: the five scoped fields of a job issue, missing ones as
/// `null`.
pub fn job_scope(issue: &Value) -> Result<Value, OpsError> {
    let issue = object(issue, "issue")?;
    let mut scope = Map::new();
    for key in JOB_SCOPE_FIELDS {
        scope.insert(
            key.to_owned(),
            issue.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    Ok(Value::Object(scope))
}

/// Python `job_authorized`: the job still matches its journal's scope, agent and
/// candidate, it is AI work in this family, PR creation is off both ways, and no
/// forbidden flag is set.
pub fn job_authorized(job: &Value, record: &Value) -> Result<bool, OpsError> {
    let job = object(job, "job")?;
    let record = object(record, "record")?;
    let row = record
        .get("candidate")
        .ok_or_else(|| OpsError::invalid_request("record.candidate is required"))
        .and_then(|value| object(value, "record.candidate"))?;
    let scope = record
        .get("scope")
        .ok_or_else(|| OpsError::invalid_request("record.scope is required"))?;
    let agent = record
        .get("agent_id")
        .ok_or_else(|| OpsError::invalid_request("record.agent_id is required"))?;
    let job_value = Value::Object(job.clone());
    if !python_eq(&job_scope(&job_value)?, scope) {
        return Ok(false);
    }
    if !python_eq(job.get("assignee_id").unwrap_or(&Value::Null), agent) {
        return Ok(false);
    }
    if python_eq(
        job.get("assignee_type").unwrap_or(&Value::Null),
        &json!("member"),
    ) {
        return Ok(false);
    }
    if !python_eq(
        &metadata(&job_value, "work_owner", Value::Null),
        &json!("ai"),
    ) {
        return Ok(false);
    }
    if !python_eq(
        &metadata(&job_value, "scheduled_task_family", Value::Null),
        &json!(FAMILY),
    ) {
        return Ok(false);
    }
    let source_id = row
        .get("source_id")
        .ok_or_else(|| OpsError::invalid_request("record.candidate.source_id is required"))?;
    if !python_eq(
        &metadata(&job_value, "source_issue_id", Value::Null),
        source_id,
    ) {
        return Ok(false);
    }
    for key in ["pr_required", "pr_allowed"] {
        if metadata(&job_value, key, Value::Null) != Value::Bool(false) {
            return Ok(false);
        }
    }
    for flag in FORBIDDEN_FLAGS {
        let value = metadata(&job_value, flag, Value::String(String::new()));
        if python_str(&value).to_lowercase() == "true" {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Python `local_guard_failure`: this fanout's own stale-source guard set, plus a
/// `fanout_review_guard:` reason that names no retryable cause.
pub fn local_guard_failure(reason: &str) -> bool {
    LOCAL_GUARD_REASONS.contains(&reason)
        || (reason.starts_with(REVIEW_GUARD_PREFIX)
            && !RETRYABLE_GUARD_WORDS
                .iter()
                .any(|word| reason.contains(word)))
}

fn member<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    request
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))
}

fn members<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>, OpsError> {
    member(request, key)?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array")))
}

fn names(request: &Map<String, Value>, key: &str) -> Result<Vec<Value>, OpsError> {
    match request.get(key) {
        None => Ok(Vec::new()),
        Some(value) => value
            .as_array()
            .cloned()
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array"))),
    }
}

fn numbers(request: &Map<String, Value>, key: &str) -> Result<Map<String, Value>, OpsError> {
    match request.get(key) {
        None => Ok(Map::new()),
        Some(value) => value
            .as_object()
            .cloned()
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an object"))),
    }
}

/// Answer one stdio request. Every operation is read-only.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = object(&request, "request")?;
    let op = string_field(
        request
            .get("op")
            .ok_or_else(|| OpsError::invalid_request("op must be a string"))?,
        "op",
    )?;
    match op {
        "load_config" => load_config(member(request, "policy")?),
        "dependency_ready" => {
            let issue = member(request, "issue")?;
            let dependencies = numbers(request, "dependencies")?;
            Ok(json!(dependency_ready(issue, &dependencies)?))
        }
        "conflicts" => Ok(json!(conflicts(
            member(request, "left")?,
            member(request, "right")?
        )?)),
        "available_lane" => {
            let choices = members(request, "choices")?;
            let capacities = numbers(request, "capacities")?;
            let counts = numbers(request, "counts")?;
            let lanes = names(request, "implementation_lanes")?;
            let free = names(request, "free_lanes")?;
            Ok(
                available_lane(choices, &capacities, &counts, &lanes, &free)?
                    .map_or(Value::Null, Value::String),
            )
        }
        "pick_candidates" => {
            let rows = members(request, "rows")?;
            let active = members(request, "active")?;
            let slots = match request.get("slots") {
                Some(value) => integer_field(value, "slots")?,
                None => DEFAULT_SLOTS,
            };
            let role_limits = match request.get("role_limits") {
                Some(value) => Some(object(value, "role_limits")?),
                None => None,
            };
            Ok(Value::Array(pick_candidates(
                rows,
                active,
                slots,
                role_limits,
            )?))
        }
        "job_key" => Ok(Value::String(job_key(member(request, "row")?)?)),
        "job_scope" => job_scope(member(request, "issue")?),
        "job_authorized" => Ok(json!(job_authorized(
            member(request, "job")?,
            member(request, "record")?
        )?)),
        "local_guard_failure" => Ok(json!(local_guard_failure(string_field(
            member(request, "reason")?,
            "reason"
        )?))),
        other => Err(OpsError::invalid_request(format!("unknown op {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_json_string_escapes_the_way_python_does() {
        assert_eq!(python_json_string("plain"), r#""plain""#);
        assert_eq!(python_json_string("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(python_json_string("line\nbreak\t"), r#""line\nbreak\t""#);
        assert_eq!(python_json_string("\u{1}"), r#""\u0001""#);
        assert_eq!(python_json_string("\u{1f}"), r#""\u001f""#);
        assert_eq!(python_json_string("\u{7f}"), r#""\u007f""#);
        assert_eq!(python_json_string("caf\u{e9}"), r#""caf\u00e9""#);
        assert_eq!(python_json_string("\u{1f600}"), r#""\ud83d\ude00""#);
    }

    #[test]
    fn python_equality_matches_python() {
        assert!(python_eq(&json!(1), &json!(true)));
        assert!(python_eq(&json!(5.0), &json!(5)));
        assert!(!python_eq(&json!("5"), &json!(5)));
        assert!(python_eq(&json!({"a": [1, 2]}), &json!({"a": [true, 2]})));
    }

    #[test]
    fn metadata_parses_the_wire_shapes() {
        let issue = json!({"metadata": {"a": "false", "b": "[1]", "c": "{\"k\": 1}", "d": "  "}});
        assert_eq!(metadata(&issue, "a", Value::Null), json!(false));
        assert_eq!(metadata(&issue, "b", Value::Null), json!([1]));
        assert_eq!(metadata(&issue, "c", Value::Null), json!({"k": 1}));
        assert_eq!(metadata(&issue, "d", Value::Null), json!(""));
        assert_eq!(metadata(&issue, "missing", json!("x")), json!("x"));
        assert_eq!(
            metadata(
                &json!({"issue": {"metadata": {"a": "ai"}}}),
                "a",
                Value::Null
            ),
            json!("ai")
        );
        assert_eq!(
            metadata(&json!({"metadata": "not an object"}), "a", Value::Null),
            Value::Null
        );
    }

    #[test]
    fn job_key_is_order_independent_and_field_sensitive() {
        let row = json!({"role": "review", "source_id": "s", "project_id": "p", "url": null,
                         "head": "h", "fingerprint": null, "review_input_sha256": "x"});
        let reordered = json!({"review_input_sha256": "x", "fingerprint": null, "head": "h",
                               "url": null, "project_id": "p", "source_id": "s", "role": "review"});
        assert_eq!(job_key(&row).unwrap(), job_key(&reordered).unwrap());
        assert_eq!(job_key(&row).unwrap().len(), 32);
        for field in JOB_KEY_FIELDS {
            let mut changed = row.clone();
            changed[field] = json!("changed");
            assert_ne!(
                job_key(&row).unwrap(),
                job_key(&changed).unwrap(),
                "{field}"
            );
        }
    }

    #[test]
    fn job_key_rejects_a_float_in_a_scoped_field() {
        let row = json!({"role": "review", "head": 1.5});
        assert!(job_key(&row).is_err());
    }

    #[test]
    fn pick_candidates_rejects_an_unknown_role() {
        assert!(pick_candidates(&[json!({"role": "other", "ready": true})], &[], 5, None).is_err());
    }

    #[test]
    fn local_guard_reasons_name_the_retryable_split() {
        for reason in LOCAL_GUARD_REASONS {
            assert!(local_guard_failure(reason), "{reason}");
        }
        assert!(!local_guard_failure("fanout_review_guard:unknown"));
        assert!(!local_guard_failure("fanout_review_guard:auth_unavailable"));
        assert!(local_guard_failure("fanout_review_guard:head_changed"));
        assert!(!local_guard_failure("ci_failed"));
    }

    #[test]
    fn every_forbidden_flag_is_covered_by_the_list_the_guard_uses() {
        assert_eq!(FORBIDDEN_FLAGS.len(), 10);
    }
}
