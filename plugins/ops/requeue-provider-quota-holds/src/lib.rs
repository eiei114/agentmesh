//! Read-only provider quota requeue decisions.
//!
//! This crate ports the decision core of the vault's
//! `requeue-provider-quota-holds.py`: `stamp`, `latest_failure`,
//! `requeue_reason`, `metadata_steps` and `metadata_command`. Python stays the
//! authority for the controller; this crate only answers what that code would
//! decide, so it starts no run, mutates no issue, writes no journal and reads
//! no clock, file, network or Multica CLI.
//!
//! `latest_failure` and the `assignee_lane_held` gate need lane health's
//! infrastructure classification of a run's `error` string. The caller
//! supplies that classification as the run's `infra_failure` flag instead of
//! this crate importing `lane_health`, so the slice stays independent of any
//! other port crate.
//!
//! `compare_reason`'s pattern (`REASON_INFRA`) is ported here because it is
//! this module's own constant, not a lane-health decision.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use time::{Duration, OffsetDateTime};

mod timestamp;

/// Run statuses that keep a hold in place (`work-queue-fanout.ACTIVE`).
pub const ACTIVE_STATUSES: [&str; 7] = [
    "queued",
    "pending",
    "running",
    "in_progress",
    "starting",
    "waiting_for_local_directory",
    "waiting_for_resources",
];

/// Run statuses `latest_failure` considers finished (`lane_health.TERMINAL`).
pub const TERMINAL_STATUSES: [&str; 5] = ["completed", "failed", "error", "cancelled", "canceled"];

/// Protected metadata flags in Python's `blocked.FLAGS` order.
///
/// `agentmesh-ops-blocked-protection` keeps the same list private on
/// `origin/main` (it is not exported), so the port defines its own copy rather
/// than changing another crate. The order and spelling are copied from
/// `blocked.FLAGS`, and `protected_fires_for_every_flag` in this crate's tests
/// iterates this exact list.
pub const PROTECTED_FLAGS: [&str; 11] = [
    "production_allowed",
    "release_allowed",
    "publish_allowed",
    "deploy_allowed",
    "requires_human_approval",
    "human_review_required",
    "risk_confirmation_required",
    "risk_selected",
    "breaking_change",
    "security_sensitive",
    "human_verification_required",
];

/// Metadata keys the requeue deletes before it writes its additions.
pub const REMOVE_KEYS: [&str; 3] = [
    "blocked_reason",
    "waiting_on",
    "todo_runner_no_action_until",
];

/// Largest metadata map the controller accepts.
pub const METADATA_KEY_LIMIT: usize = 50;

/// Largest compact metadata encoding the controller accepts (`8192 - 256`).
pub const METADATA_BYTE_LIMIT: usize = 8192 - 256;

const ACTIVE: &str = "active_run";
const TERMINAL_UNKNOWN: &str = "terminal_run_unknown";
const NOT_INFRA: &str = "latest_run_not_infra_failure";
const NO_NEWER_RUN: &str = "no_newer_completed_agent_run";
const METADATA_CAPACITY: &str = "metadata_capacity";
const LANE_STREAK: usize = 3;
const LANE_WINDOW_HOURS: i64 = 3;
const REQUEUE_NOTE: &str = "Provider recovered; retry after infrastructure failure ";

// Python truthiness, used wherever the controller writes `value or`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

// Python `str(value)`. Container values render as compact JSON: the decision
// only ever compares the result with `"true"` or searches it for a reason
// fragment, and both read the same as Python's `repr`. Floats follow JSON
// spelling (`1e-7`) rather than Python's (`1e-07`); metadata values in the
// Multica wire shape are strings.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

// Python `str(value or "")`.
fn python_text(value: Option<&Value>) -> String {
    match value {
        Some(value) if truthy(value) => python_str(value),
        _ => String::new(),
    }
}

// Python `==`, where `1 == True` and `1.0 == 1`.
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

// `REASON_INFRA`: `\b(402|429|503)\b`, `insufficient[_ ]balance`, `quota`,
// `coding[_ ]plan`, case-insensitively. The literal fragments need no boundary;
// only the status codes do, and Python's `\b` for a `str` pattern is Unicode
// aware, so the check is a Unicode word character on each side.
fn reason_is_infra(reason: &str) -> bool {
    let lowered = reason.to_lowercase();
    const FRAGMENTS: [&str; 5] = [
        "quota",
        "insufficient_balance",
        "insufficient balance",
        "coding_plan",
        "coding plan",
    ];
    if FRAGMENTS.iter().any(|fragment| lowered.contains(fragment)) {
        return true;
    }
    ["402", "429", "503"]
        .iter()
        .any(|code| contains_word(&lowered, code))
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(offset) = haystack[from..].find(needle) {
        let start = from + offset;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        let bounded = before.is_none_or(|ch| !is_word(ch)) && after.is_none_or(|ch| !is_word(ch));
        if bounded {
            return true;
        }
        // The needle is ASCII digits, so the byte after it starts the next
        // character boundary.
        from = start + 1;
    }
    false
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn run_object(run: &Value) -> Result<&Map<String, Value>, OpsError> {
    run.as_object()
        .ok_or_else(|| OpsError::invalid_request("each run must be an object"))
}

// `issue["metadata"]`, where Python's `(issue.get("metadata") or {})` reads an
// absent or null value as an empty map and a non-object raises `AttributeError`.
fn metadata_of(issue: &Map<String, Value>) -> Result<Option<&Map<String, Value>>, OpsError> {
    match issue.get("metadata") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(metadata)) => Ok(Some(metadata)),
        Some(_) => Err(OpsError::invalid_request(
            "issue.metadata must be an object or null",
        )),
    }
}

/// Python `stamp(run)`: the run's `completed_at` (else `created_at`) when it
/// carries an offset, otherwise `None`.
pub fn stamp(run: &Map<String, Value>) -> Option<OffsetDateTime> {
    let raw = run
        .get("completed_at")
        .filter(|value| truthy(value))
        .or_else(|| run.get("created_at"))?;
    let Value::String(text) = raw else {
        return None;
    };
    timestamp::parse(text)
}

/// Python `latest_failure`: the latest terminal run when it is an
/// infrastructure failure, else the rejection Python raises.
///
/// A rejection is a decision, not a transport error, so it is returned as
/// [`OpsError::failed`] with Python's own reason string.
pub fn latest_failure(runs: &[Value], allow_active: bool) -> Result<Value, OpsError> {
    let runs = runs
        .iter()
        .map(run_object)
        .collect::<Result<Vec<_>, OpsError>>()?;
    if !allow_active
        && runs.iter().any(|run| {
            run.get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| ACTIVE_STATUSES.contains(&status))
        })
    {
        return Err(OpsError::failed(ACTIVE));
    }
    let mut stamped: Vec<(&Map<String, Value>, OffsetDateTime)> = Vec::new();
    for run in runs {
        let terminal = run
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| TERMINAL_STATUSES.contains(&status));
        if !terminal {
            continue;
        }
        let Some(stamp) = stamp(run) else {
            return Err(OpsError::failed(TERMINAL_UNKNOWN));
        };
        stamped.push((run, stamp));
    }
    let Some(first) = stamped.first() else {
        return Err(OpsError::failed(TERMINAL_UNKNOWN));
    };
    // Python's `max` keeps the first maximal item.
    let mut latest: &Map<String, Value> = first.0;
    let mut latest_stamp = first.1;
    for (run, stamp) in &stamped[1..] {
        if *stamp > latest_stamp {
            latest = run;
            latest_stamp = *stamp;
        }
    }
    let status = latest.get("status").and_then(Value::as_str);
    let has_id = latest.get("id").is_some_and(truthy);
    let infra = latest.get("infra_failure").is_some_and(truthy);
    if !matches!(status, Some("failed" | "error")) || !has_id || !infra {
        return Err(OpsError::failed(NOT_INFRA));
    }
    Ok(Value::Object((*latest).clone()))
}

/// `lane_health.infra_failure(tasks, now)`: whether the newest three terminal
/// runs inside the three-hour window all failed with an infrastructure error.
fn lane_held(tasks: &[Value], now: OffsetDateTime) -> Result<bool, OpsError> {
    let mut recent: Vec<(OffsetDateTime, &Map<String, Value>)> = Vec::new();
    for task in tasks {
        let task = run_object(task)?;
        let status = python_text(task.get("status")).to_lowercase();
        if !TERMINAL_STATUSES.contains(&status.as_str()) {
            continue;
        }
        let Some(done) = stamp(task) else {
            continue;
        };
        if now - done <= Duration::hours(LANE_WINDOW_HOURS) {
            recent.push((done, task));
        }
    }
    // Python's `sort(reverse=True)` is stable: equal stamps keep input order.
    recent.sort_by_key(|(done, _)| std::cmp::Reverse(*done));
    if recent.len() < LANE_STREAK {
        return Ok(false);
    }
    Ok(recent[..LANE_STREAK].iter().all(|(_, task)| {
        let status = python_text(task.get("status")).to_lowercase();
        matches!(status.as_str(), "failed" | "error")
            && task.get("infra_failure").is_some_and(truthy)
    }))
}

/// Python `requeue_reason`: `None` when the requeue may proceed, else the first
/// reason it must not.
pub fn requeue_reason(
    issue: &Map<String, Value>,
    failed: &Map<String, Value>,
    tasks: &[Value],
    now: OffsetDateTime,
) -> Result<Option<String>, OpsError> {
    if issue.get("status").and_then(Value::as_str) != Some("blocked") {
        return Ok(Some("in_review_label_only".to_owned()));
    }
    let metadata = metadata_of(issue)?;
    let read = |key: &str| metadata.and_then(|entries| entries.get(key));
    if issue.get("assignee_type").and_then(Value::as_str) == Some("member")
        || read("work_owner").and_then(Value::as_str) == Some("human")
    {
        return Ok(Some("human_owned".to_owned()));
    }
    for flag in PROTECTED_FLAGS {
        if python_text(read(flag)).to_lowercase() == "true" {
            return Ok(Some(format!("protected:{flag}")));
        }
    }
    if !reason_is_infra(&python_text(read("blocked_reason"))) {
        return Ok(Some("blocked_reason_not_infra".to_owned()));
    }
    if lane_held(tasks, now)? {
        return Ok(Some("assignee_lane_held".to_owned()));
    }
    let failed_stamp = stamp(failed).ok_or_else(|| {
        OpsError::invalid_request("failed run must carry an offset-bearing timestamp")
    })?;
    let newer = tasks.iter().try_fold(false, |found, task| {
        if found {
            return Ok(true);
        }
        let task = run_object(task)?;
        Ok(
            task.get("status").and_then(Value::as_str) == Some("completed")
                && stamp(task).is_some_and(|stamp| stamp > failed_stamp),
        )
    })?;
    if !newer {
        return Ok(Some(NO_NEWER_RUN.to_owned()));
    }
    Ok(None)
}

/// Python `metadata_steps`: the delete-then-set transaction, re-checked against
/// the metadata capacity limits after every step.
pub fn metadata_steps(
    issue: &Map<String, Value>,
    failed: &Map<String, Value>,
) -> Result<Vec<Value>, OpsError> {
    let Some(metadata) = metadata_of(issue)? else {
        return Err(OpsError::invalid_request(
            "issue.metadata must be an object for metadata_steps",
        ));
    };
    let mut state = metadata.clone();
    let Some(blocked_reason) = state.get("blocked_reason").cloned() else {
        return Err(OpsError::invalid_request(
            "issue.metadata.blocked_reason is required",
        ));
    };
    let failed_id = failed
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("failed run must carry a string id"))?;
    let additions = [
        ("previous_blocked_reason", blocked_reason),
        (
            "todo_runner_ignore_terminal_run_id",
            Value::String(failed_id.to_owned()),
        ),
        (
            "requeue_note",
            Value::String(format!("{REQUEUE_NOTE}{failed_id}")),
        ),
    ];
    let mut steps = Vec::new();
    for key in REMOVE_KEYS {
        if state.contains_key(key) {
            steps.push(json!({ "delete": key }));
        }
    }
    for (key, value) in additions {
        let current = state.get(key).unwrap_or(&Value::Null);
        if !python_eq(current, &value) {
            steps.push(json!({ "set": key, "value": value }));
        }
    }
    for step in &steps {
        let step = step
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("each step must be an object"))?;
        if let Some(key) = step.get("delete").and_then(Value::as_str) {
            state.remove(key);
        } else if let (Some(key), Some(value)) =
            (step.get("set").and_then(Value::as_str), step.get("value"))
        {
            state.insert(key.to_owned(), value.clone());
        }
        let encoded = serde_json::to_string(&state).unwrap_or_default();
        if state.len() > METADATA_KEY_LIMIT || encoded.len() > METADATA_BYTE_LIMIT {
            return Err(OpsError::failed(METADATA_CAPACITY));
        }
    }
    Ok(steps)
}

/// Python `metadata_command`: the pure command vector for one metadata step.
pub fn metadata_command(
    reference: &str,
    step: &Map<String, Value>,
) -> Result<Vec<String>, OpsError> {
    if let Some(key) = step.get("delete") {
        let key = key
            .as_str()
            .ok_or_else(|| OpsError::invalid_request("step.delete must be a string"))?;
        return Ok(vec![
            "issue".to_owned(),
            "metadata".to_owned(),
            "delete".to_owned(),
            reference.to_owned(),
            "--key".to_owned(),
            key.to_owned(),
        ]);
    }
    let key = step
        .get("set")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("step must carry delete or set"))?;
    let value = step
        .get("value")
        .ok_or_else(|| OpsError::invalid_request("a set step needs a value"))?;
    Ok(vec![
        "issue".to_owned(),
        "metadata".to_owned(),
        "set".to_owned(),
        reference.to_owned(),
        "--key".to_owned(),
        key.to_owned(),
        "--value".to_owned(),
        python_str(value),
        "--type".to_owned(),
        "string".to_owned(),
    ])
}

fn member<'a>(
    request: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    request
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))?
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an object")))
}

fn members<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>, OpsError> {
    request
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array")))
}

/// Answer one stdio request. Every operation is read-only.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("operation must be a string"))?;
    match operation {
        "stamp" => {
            let run = member(request, "run")?;
            Ok(stamp(run)
                .map(|stamp| Value::String(timestamp::isoformat(stamp)))
                .unwrap_or(Value::Null))
        }
        "latest_failure" => {
            let runs = members(request, "runs")?;
            let allow_active = request.get("allow_active").is_some_and(truthy);
            latest_failure(runs, allow_active)
        }
        "requeue_reason" => {
            let issue = member(request, "issue")?;
            let failed = member(request, "failed")?;
            let tasks = members(request, "tasks")?;
            let now = request
                .get("now")
                .and_then(Value::as_str)
                .and_then(timestamp::parse)
                .ok_or_else(|| {
                    OpsError::invalid_request("now must be an offset-bearing RFC 3339 timestamp")
                })?;
            Ok(requeue_reason(issue, failed, tasks, now)?.map_or(Value::Null, Value::String))
        }
        "metadata_steps" => {
            let issue = member(request, "issue")?;
            let failed = member(request, "failed")?;
            Ok(Value::Array(metadata_steps(issue, failed)?))
        }
        "metadata_command" => {
            let reference = request
                .get("ref")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("ref must be a string"))?;
            let step = member(request, "step")?;
            Ok(json!(metadata_command(reference, step)?))
        }
        _ => Err(OpsError::invalid_request("unsupported operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn blocked_issue(metadata: Value) -> Map<String, Value> {
        let mut issue = Map::new();
        issue.insert("id".to_owned(), json!("issue-1"));
        issue.insert("status".to_owned(), json!("blocked"));
        issue.insert("assignee_type".to_owned(), json!("agent"));
        issue.insert("metadata".to_owned(), metadata);
        issue
    }

    fn now() -> OffsetDateTime {
        datetime!(2026-12-01 04:00:00 UTC)
    }

    fn failed_run(stamp: &str) -> Map<String, Value> {
        let mut run = Map::new();
        run.insert("id".to_owned(), json!("run-1"));
        run.insert("status".to_owned(), json!("failed"));
        run.insert("completed_at".to_owned(), json!(stamp));
        run.insert("infra_failure".to_owned(), json!(true));
        run
    }

    fn accepted_tasks() -> Vec<Value> {
        vec![json!({
            "id": "task-newer",
            "status": "completed",
            "completed_at": "2026-12-01T03:50:00Z",
        })]
    }

    fn reason(issue: &Map<String, Value>) -> Option<String> {
        requeue_reason(
            issue,
            &failed_run("2026-12-01T03:00:00Z"),
            &accepted_tasks(),
            now(),
        )
        .unwrap()
    }

    #[test]
    fn protected_fires_for_every_flag() {
        assert_eq!(PROTECTED_FLAGS.len(), 11);
        for flag in PROTECTED_FLAGS {
            let issue =
                blocked_issue(json!({ "work_owner": "ai", "blocked_reason": "429", flag: "true" }));
            assert_eq!(reason(&issue), Some(format!("protected:{flag}")), "{flag}");
            let issue =
                blocked_issue(json!({ "work_owner": "ai", "blocked_reason": "429", flag: "TRUE" }));
            assert_eq!(reason(&issue), Some(format!("protected:{flag}")), "{flag}");
        }
    }

    #[test]
    fn boolean_true_protects_and_false_does_not() {
        let issue = blocked_issue(
            json!({ "work_owner": "ai", "blocked_reason": "429", "release_allowed": true }),
        );
        assert_eq!(reason(&issue), Some("protected:release_allowed".to_owned()));
        let issue = blocked_issue(
            json!({ "work_owner": "ai", "blocked_reason": "429", "release_allowed": false }),
        );
        assert_eq!(reason(&issue), None);
    }

    #[test]
    fn blocked_reason_needs_the_whole_status_code() {
        assert!(reason_is_infra("HTTP 429 from the provider"));
        assert!(reason_is_infra("insufficient balance"));
        assert!(reason_is_infra("coding plan"));
        assert!(reason_is_infra("quota"));
        assert!(!reason_is_infra("14029 held"));
        assert!(!reason_is_infra("4290 held"));
        assert!(!reason_is_infra(""));
    }

    #[test]
    fn latest_failure_keeps_the_first_of_equal_stamps() {
        let runs = vec![
            json!({ "id": "run-a", "status": "failed", "completed_at": "2026-12-01T03:00:00Z", "infra_failure": true }),
            json!({ "id": "run-b", "status": "failed", "completed_at": "2026-12-01T03:00:00Z", "infra_failure": true }),
        ];
        let latest = latest_failure(&runs, false).unwrap();
        assert_eq!(latest["id"], json!("run-a"));
    }

    #[test]
    fn metadata_steps_delete_before_set() {
        let issue = blocked_issue(json!({
            "blocked_reason": "429",
            "waiting_on": "provider",
            "todo_runner_no_action_until": "2026-12-02T00:00:00Z",
            "previous_blocked_reason": "429",
        }));
        let steps = metadata_steps(&issue, &failed_run("2026-12-01T03:00:00Z")).unwrap();
        let keys = steps
            .iter()
            .map(|step| {
                step.get("delete")
                    .or_else(|| step.get("set"))
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec![
                "blocked_reason",
                "waiting_on",
                "todo_runner_no_action_until",
                "todo_runner_ignore_terminal_run_id",
                "requeue_note",
            ]
        );
        assert_eq!(steps[0], json!({ "delete": "blocked_reason" }));
    }

    #[test]
    fn metadata_steps_reject_the_byte_budget() {
        let long = "x".repeat(METADATA_BYTE_LIMIT);
        let issue = blocked_issue(json!({ "blocked_reason": "429", "notes": long }));
        let error = metadata_steps(&issue, &failed_run("2026-12-01T03:00:00Z")).unwrap_err();
        assert_eq!(error.message, "metadata_capacity");
    }

    #[test]
    fn metadata_steps_reject_a_fifty_first_key() {
        let mut metadata = Map::new();
        metadata.insert("blocked_reason".to_owned(), json!("429"));
        for index in 0..50 {
            metadata.insert(format!("key-{index}"), json!("v"));
        }
        let issue = blocked_issue(Value::Object(metadata));
        let error = metadata_steps(&issue, &failed_run("2026-12-01T03:00:00Z")).unwrap_err();
        assert_eq!(error.message, "metadata_capacity");
    }

    #[test]
    fn metadata_command_carries_the_value_as_a_string() {
        let step = json!({ "set": "requeue_note", "value": "retry" });
        let command = metadata_command("issue-1", step.as_object().unwrap()).unwrap();
        assert_eq!(
            command,
            vec![
                "issue",
                "metadata",
                "set",
                "issue-1",
                "--key",
                "requeue_note",
                "--value",
                "retry",
                "--type",
                "string",
            ]
        );
        let step = json!({ "delete": "blocked_reason" });
        let command = metadata_command("issue-1", step.as_object().unwrap()).unwrap();
        assert_eq!(
            command,
            vec![
                "issue",
                "metadata",
                "delete",
                "issue-1",
                "--key",
                "blocked_reason"
            ]
        );
    }
}
