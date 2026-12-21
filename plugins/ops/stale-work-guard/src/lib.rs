//! Stale AI work guard: the plan and decision core.
//!
//! This crate ports the deterministic half of the vault's
//! `Scripts/stale_work_guard.py`: policy merge, the human-owned skip, the
//! candidate filter, the restart/close decision, the Japanese comment texts, the
//! command plan and the `sweep` orchestration up to the plan. The Multica CLI
//! reads the Python class makes (`restart_step`, `entered_at`, `busy`,
//! `pr_urls`) and its state-file writes stay out of the crate: the request
//! carries the board rows already annotated with the facts those calls produce,
//! and the crate answers with the plan. With `apply` true it returns the plans
//! and the `applied` list it would write; it never mutates a real issue.
//!
//! Nothing here reads the clock, the file system, the network, git or Multica.

mod stamp;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};
use stamp::Stamp;

/// `STALE_NOTE_KEYS`: the metadata a restart clears.
const STALE_NOTE_KEYS: [&str; 5] = [
    "blocked_reason",
    "next_owner_action",
    "waiting_on",
    "blocked_recovery_next_action",
    "todo_runner_no_action_until",
];

/// `STATUS_LABEL`.
const STATUS_LABEL: [(&str, &str); 6] = [
    ("blocked", "blocked"),
    ("todo", "todo"),
    ("qoder_patch", "Qoder patch 取り込み"),
    ("in_review", "レビュー待ち"),
    ("started_2", "修正要求"),
    ("started_3", "配送"),
];

/// The four policy keys `sweep` echoes back.
const POLICY_ECHO: [&str; 4] = [
    "restart_blocked_days",
    "close_after_restart_days",
    "close_days",
    "max_actions_per_tick",
];

/// What Python raises when a naive and an aware `datetime` are subtracted.
const NAIVE_AWARE: &str = "can't subtract offset-naive and offset-aware datetimes";

const MICROS_PER_DAY: f64 = 86_400_000_000.0;

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `parse` (`:39`): `datetime.fromisoformat` after `Z -> +00:00`, else `None`.
fn parse_stamp(value: &Value) -> Option<Stamp> {
    match value {
        Value::String(text) if !text.is_empty() => stamp::parse(text),
        // `str()` of any other falsy-or-not JSON value is never a valid ISO date.
        _ => None,
    }
}

/// The merged policy: `DEFAULTS` over `sweep_policy["stale_work"]`.
struct Policy(Map<String, Value>);

impl Policy {
    fn number(&self, key: &str) -> Result<f64, OpsError> {
        self.0
            .get(key)
            .filter(|value| value.is_number())
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid(format!("policy.{key} must be a number")))
    }

    fn enabled(&self) -> bool {
        self.0.get("enabled").is_some_and(truthy)
    }

    fn steps(&self) -> Result<&[Value], OpsError> {
        self.0
            .get("steps")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .ok_or_else(|| invalid("policy.steps must be an array"))
    }
}

/// `policy_of` (`:42`) with `DEFAULTS` (`:29`).
fn policy_of(sweep_policy: &Value) -> Result<Policy, OpsError> {
    let mut map = Map::new();
    map.insert("enabled".into(), json!(true));
    map.insert("restart_blocked_days".into(), json!(7));
    map.insert("close_after_restart_days".into(), json!(3));
    map.insert("close_days".into(), json!(10));
    map.insert("max_actions_per_tick".into(), json!(5));
    map.insert(
        "steps".into(),
        json!([
            "blocked",
            "todo",
            "qoder_patch",
            "in_review",
            "started_2",
            "started_3"
        ]),
    );
    let stale = match sweep_policy {
        Value::Object(policy) => policy.get("stale_work"),
        Value::Null => None,
        _ => return Err(invalid("sweep_policy must be an object")),
    };
    match stale {
        None => {}
        Some(value) if !truthy(value) => {}
        Some(Value::Object(overrides)) => {
            for (key, value) in overrides {
                map.insert(key.clone(), value.clone());
            }
        }
        Some(_) => return Err(invalid("sweep_policy.stale_work must be an object")),
    }
    Ok(Policy(map))
}

fn as_object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .as_object()
        .ok_or_else(|| invalid(format!("{what} must be an object")))
}

fn field<'a>(request: &'a Value, key: &str) -> Result<&'a Value, OpsError> {
    request
        .get(key)
        .ok_or_else(|| invalid(format!("missing {key}")))
}

fn stamp_field(request: &Value, key: &str) -> Result<Stamp, OpsError> {
    parse_stamp(field(request, key)?).ok_or_else(|| invalid(format!("{key} is not an ISO time")))
}

fn str_of<'a>(value: &'a Value, what: &str) -> Result<&'a str, OpsError> {
    value
        .as_str()
        .ok_or_else(|| invalid(format!("{what} must be a string")))
}

/// `human_owned` (`:47`).
fn human_owned(issue: &Map<String, Value>) -> bool {
    if issue.get("assignee_type") == Some(&json!("member")) {
        return true;
    }
    match metadata(issue, "work_owner", Value::Null) {
        Value::String(owner) => {
            matches!(owner.to_lowercase().as_str(), "human" | "member" | "owner")
        }
        _ => false,
    }
}

/// `timedelta(days=days)` in microseconds (round half to even).
fn days_to_micros(days: f64) -> i128 {
    (days * MICROS_PER_DAY).round_ties_even() as i128
}

/// `candidates` (`:110`).
fn candidates<'a>(
    board: &'a [Value],
    now: Stamp,
    policy: &Policy,
) -> Result<Vec<&'a Map<String, Value>>, OpsError> {
    let steps = policy.steps()?;
    let floor = policy
        .number("restart_blocked_days")?
        .min(policy.number("close_after_restart_days")?)
        .min(policy.number("close_days")?);
    let floor_micros = days_to_micros(floor);
    let mut out = Vec::new();
    for row in board {
        let issue = as_object(row, "board row")?;
        let listed = issue
            .get("status")
            .is_some_and(|status| steps.contains(status));
        if !listed || human_owned(issue) {
            continue;
        }
        // The step cannot be older than the issue: rows without a creation time
        // are never guessed.
        let Some(created) = issue.get("created_at").and_then(parse_stamp) else {
            continue;
        };
        let age = now
            .minus(created)
            .ok_or_else(|| OpsError::failed(NAIVE_AWARE))?;
        if age < floor_micros {
            continue;
        }
        out.push(issue);
    }
    // Python sorts on `str(created_at)`; code-point order equals UTF-8 byte order.
    out.sort_by(|a, b| created_key(a).cmp(created_key(b)));
    Ok(out)
}

fn created_key(issue: &Map<String, Value>) -> &str {
    issue
        .get("created_at")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// `age = (now - entered).total_seconds() / 86400`, or the naive/aware error text.
fn age_days(now: Stamp, entered: Stamp) -> Result<f64, String> {
    let micros = now.minus(entered).ok_or_else(|| NAIVE_AWARE.to_owned())?;
    Ok(micros as f64 / 1e6 / 86_400.0)
}

/// Python's `%d` of a float: truncation toward zero.
fn py_d(value: f64) -> i64 {
    value as i64
}

/// The result of `decide`: action, reason, age.
type Decision = (Option<&'static str>, Option<String>);

/// `decide` (`:126`).
fn decide(policy: &Policy, status: &str, age: f64, state: &Value) -> Result<Decision, OpsError> {
    let restart = state.get("stale_restart").is_some_and(truthy);
    let blocked = status == "blocked";
    if blocked && restart && age >= policy.number("close_after_restart_days")? {
        return Ok((
            Some("close"),
            Some("blocked_again_after_stale_restart".into()),
        ));
    }
    if blocked && !restart && age >= policy.number("restart_blocked_days")? {
        return Ok((
            Some("restart"),
            Some(format!("blocked_{}d_first_restart", py_d(age))),
        ));
    }
    if age >= policy.number("close_days")? {
        return Ok((Some("close"), Some(format!("{status}_{}d", py_d(age)))));
    }
    Ok((None, None))
}

fn status_label(status: &str) -> &str {
    STATUS_LABEL
        .iter()
        .find(|(key, _)| *key == status)
        .map_or(status, |(_, label)| label)
}

/// `comment` (`:142`).
fn comment(
    policy: &Policy,
    status: &str,
    action: &str,
    reason: &str,
    age: f64,
    prs: &[String],
    dest: &str,
) -> Result<String, OpsError> {
    let step = status_label(status);
    if action == "restart" {
        return Ok(format!(
            "放置防止（Stale Work Guard）: `{step}` のまま {age:.1} 日たったので、止まった理由のメモを外して {dest} に戻しました。担当が最初からやり直します。もう一度 blocked になり {} 日たつと、自動でキャンセルします。",
            py_d(policy.number("close_after_restart_days")?)
        ));
    }
    let mut lines = vec![
        format!(
            "放置防止（Stale Work Guard）: `{step}` のまま {age:.1} 日たったので、キャンセルしました（{reason}）。"
        ),
        "本人指示（2026-12-02）「10日以上放置されたままにしない」による自動の回収です。".to_owned(),
    ];
    if !prs.is_empty() {
        lines.push(format!("紐づく PR は閉じていません: {}", prs.join(", ")));
    }
    lines.push(
        "まだ必要な作業なら、保守 seed planner が origin/main の現状から作り直します。この issue を再開する必要はありません。"
            .to_owned(),
    );
    Ok(lines.join("\n\n"))
}

/// `key in (issue.get("metadata") or {})`.
fn has_metadata_key(issue: &Map<String, Value>, key: &str) -> bool {
    match issue.get("metadata") {
        Some(Value::Object(map)) => map.contains_key(key),
        Some(Value::String(text)) => text.contains(key),
        Some(Value::Array(items)) => items.iter().any(|item| item == &json!(key)),
        _ => false,
    }
}

fn strings(parts: &[&str]) -> Value {
    Value::Array(parts.iter().map(|part| json!(part)).collect())
}

/// `plan_commands` (`:170`).
fn plan_commands(
    issue: &Map<String, Value>,
    id: &str,
    action: &str,
    text: &str,
    dest: &str,
    now: Stamp,
) -> Value {
    let mut commands = vec![strings(&["issue", "comment", "add", id, "--content", text])];
    if action == "restart" {
        for key in STALE_NOTE_KEYS {
            if has_metadata_key(issue, key) {
                commands.push(strings(&["issue", "metadata", "delete", id, "--key", key]));
            }
        }
        commands.push(strings(&["issue", "status", id, dest]));
    } else {
        commands.push(strings(&[
            "issue",
            "metadata",
            "set",
            id,
            "--key",
            "stale_auto_closed",
            "--value",
            &now.isoformat(),
            "--type",
            "string",
        ]));
        commands.push(strings(&["issue", "status", id, "cancelled", "--no-start"]));
    }
    Value::Array(commands)
}

/// `release_reservations` (`:186`).
fn release_reservations(state: &Value) -> Value {
    let mut state = state.clone();
    if let Some(cycles) = state
        .get_mut("native_cycles")
        .and_then(Value::as_object_mut)
    {
        for cycle in cycles.values_mut() {
            if cycle.get("status") == Some(&json!("assessing")) {
                cycle["status"] = json!("abandoned_by_stale_guard");
            }
        }
    }
    state
}

fn float(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Python's `round(value, 2)` (correctly rounded decimal, ties to even).
fn round2(value: f64) -> f64 {
    format!("{value:.2}").parse().unwrap_or(value)
}

fn count_skip(skipped: &mut Map<String, Value>, key: &str) {
    let seen = skipped.get(key).and_then(Value::as_i64).unwrap_or(0);
    skipped.insert(key.to_owned(), json!(seen + 1));
}

/// The `sweep` orchestration (`:195`) up to the plan.
fn sweep(request: &Value) -> Result<Value, OpsError> {
    let board = field(request, "board")?
        .as_array()
        .ok_or_else(|| invalid("board must be an array"))?;
    let now = stamp_field(request, "now")?;
    let policy = policy_of(request.get("sweep_policy").unwrap_or(&Value::Null))?;
    let apply = request.get("apply").is_some_and(truthy);
    let processed: &[Value] = match request.get("processed") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(_) => return Err(invalid("processed must be an array")),
    };
    let states = match request.get("states") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => return Err(invalid("states must be an object")),
    };

    let mut echoed = Map::new();
    for key in POLICY_ECHO {
        echoed.insert(
            key.to_owned(),
            policy.0.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    let mut checked = 0_u64;
    let mut plans: Vec<Value> = Vec::new();
    let mut applied: Vec<Value> = Vec::new();
    let mut skipped = Map::new();
    let mut errors: Vec<Value> = Vec::new();
    let finish = |checked, plans, applied, skipped, errors| {
        json!({
            "enabled": policy.enabled(),
            "policy": echoed,
            "checked": checked,
            "plans": plans,
            "applied": applied,
            "skipped": skipped,
            "errors": errors,
        })
    };
    if !policy.enabled() {
        return Ok(finish(checked, plans, applied, skipped, errors));
    }

    let cap = policy.number("max_actions_per_tick")?;
    let mut spent = 0_u64;
    for issue in candidates(board, now, &policy)? {
        let id = str_of(issue.get("id").unwrap_or(&Value::Null), "board row id")?;
        if processed.contains(&json!(id)) {
            continue;
        }
        if spent as f64 >= cap {
            count_skip(&mut skipped, "per_tick_cap");
            continue;
        }
        checked += 1;
        let Some(entered) = issue.get("entered_at").and_then(parse_stamp) else {
            count_skip(&mut skipped, "age_unknown");
            continue;
        };
        let state = states
            .and_then(|map| map.get(id))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let status = str_of(issue.get("status").unwrap_or(&Value::Null), "status")?;
        let age = match age_days(now, entered) {
            Ok(age) => age,
            Err(message) => {
                errors.push(json!({
                    "key": issue.get("identifier").cloned().unwrap_or(Value::Null),
                    "reason": format!("stale_guard:{message}"),
                }));
                continue;
            }
        };
        let (Some(action), Some(reason)) = decide(&policy, status, age, &state)? else {
            continue;
        };
        let mut plan = Map::new();
        plan.insert("issue".into(), json!(id));
        plan.insert(
            "key".into(),
            issue.get("identifier").cloned().unwrap_or(Value::Null),
        );
        plan.insert(
            "title".into(),
            issue.get("title").cloned().unwrap_or(Value::Null),
        );
        plan.insert("status".into(), json!(status));
        plan.insert("entered_at".into(), json!(entered.isoformat()));
        plan.insert("age_days".into(), float(round2(age)));
        plan.insert("action".into(), json!(action));
        plan.insert("reason".into(), json!(reason));
        if let Some(busy) = issue.get("busy").filter(|busy| truthy(busy)) {
            plan.insert("deferred".into(), busy.clone());
            plans.push(Value::Object(plan));
            continue;
        }
        let prs: Vec<String> = if action == "close" {
            match issue.get("open_prs") {
                Some(Value::Array(urls)) => urls
                    .iter()
                    .map(|url| str_of(url, "open_prs entry").map(str::to_owned))
                    .collect::<Result<_, _>>()?,
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let dest = if action == "restart" {
            issue
                .get("restart_step")
                .and_then(Value::as_str)
                .unwrap_or("todo")
        } else {
            "cancelled"
        };
        let text = comment(&policy, status, action, &reason, age, &prs, dest)?;
        plan.insert("open_prs".into(), json!(prs));
        plan.insert(
            "commands".into(),
            plan_commands(issue, id, action, &text, dest, now),
        );
        if !apply {
            plans.push(Value::Object(plan));
            continue;
        }
        let current = match issue.get("current") {
            Some(Value::Object(current)) => current,
            _ => issue,
        };
        if current.get("status") != issue.get("status") || human_owned(current) {
            plan.insert("deferred".into(), json!("source_changed_before_write"));
            plans.push(Value::Object(plan));
            continue;
        }
        plans.push(Value::Object(plan));
        spent += 1;
        applied.push(json!({
            "key": issue.get("identifier").cloned().unwrap_or(Value::Null),
            "action": action,
            "to": dest,
        }));
    }
    Ok(finish(checked, plans, applied, skipped, errors))
}

/// Handle one request document; `op` selects the ported function.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("request must carry an op string"))?
        .to_owned();
    match op.as_str() {
        "parse" => Ok(parse_stamp(field(&request, "value")?)
            .map_or(Value::Null, |stamp| json!(stamp.isoformat()))),
        "policy_of" => Ok(Value::Object(
            policy_of(request.get("sweep_policy").unwrap_or(&Value::Null))?.0,
        )),
        "human_owned" => Ok(json!(human_owned(as_object(
            field(&request, "issue")?,
            "issue"
        )?))),
        "candidates" => {
            let board = field(&request, "board")?
                .as_array()
                .ok_or_else(|| invalid("board must be an array"))?;
            let policy = policy_of(request.get("sweep_policy").unwrap_or(&Value::Null))?;
            let rows = candidates(board, stamp_field(&request, "now")?, &policy)?;
            Ok(Value::Array(
                rows.into_iter()
                    .map(|row| Value::Object(row.clone()))
                    .collect(),
            ))
        }
        "decide" => {
            let issue = as_object(field(&request, "issue")?, "issue")?;
            let status = str_of(issue.get("status").unwrap_or(&Value::Null), "issue.status")?;
            let now = stamp_field(&request, "now")?;
            let entered = stamp_field(&request, "entered")?;
            let policy = policy_of(request.get("sweep_policy").unwrap_or(&Value::Null))?;
            let state = request.get("state").cloned().unwrap_or_else(|| json!({}));
            let age = age_days(now, entered).map_err(OpsError::failed)?;
            let (action, reason) = decide(&policy, status, age, &state)?;
            Ok(json!([action, reason, age]))
        }
        "comment" => {
            let issue = as_object(field(&request, "issue")?, "issue")?;
            let status = str_of(issue.get("status").unwrap_or(&Value::Null), "issue.status")?;
            let policy = policy_of(request.get("sweep_policy").unwrap_or(&Value::Null))?;
            let action = str_of(field(&request, "action")?, "action")?;
            let reason = str_of(field(&request, "reason")?, "reason")?;
            let age = field(&request, "age")?
                .as_f64()
                .ok_or_else(|| invalid("age must be a number"))?;
            let prs: Vec<String> = match request.get("prs") {
                Some(Value::Array(urls)) => urls
                    .iter()
                    .map(|url| str_of(url, "prs entry").map(str::to_owned))
                    .collect::<Result<_, _>>()?,
                None | Some(Value::Null) => Vec::new(),
                Some(_) => return Err(invalid("prs must be an array")),
            };
            let dest = request
                .get("dest")
                .map_or(Ok("todo"), |dest| str_of(dest, "dest"))?;
            Ok(json!(comment(
                &policy, status, action, reason, age, &prs, dest
            )?))
        }
        "plan_commands" => {
            let issue = as_object(field(&request, "issue")?, "issue")?;
            let id = str_of(issue.get("id").unwrap_or(&Value::Null), "issue.id")?;
            let action = str_of(field(&request, "action")?, "action")?;
            let text = str_of(field(&request, "text")?, "text")?;
            let dest = request
                .get("dest")
                .map_or(Ok("todo"), |dest| str_of(dest, "dest"))?;
            let now = stamp_field(&request, "now")?;
            Ok(plan_commands(issue, id, action, text, dest, now))
        }
        "release_reservations" => Ok(release_reservations(field(&request, "state")?)),
        "sweep" => sweep(&request),
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_like_python() {
        assert!((round2(8.666_666) - 8.67).abs() < f64::EPSILON);
        assert!((round2(0.125) - 0.12).abs() < f64::EPSILON);
    }

    #[test]
    fn truncates_like_percent_d() {
        assert_eq!(py_d(11.9), 11);
        assert_eq!(py_d(-0.5), 0);
    }
}
