//! Read-only flow-stall detection and stall-repair eligibility.
//!
//! Port of the decision core of the vault's `repair-flow-stall.py`: whether AI
//! work stopped flowing, which held issue the stall worker may take, and in
//! which order. Python stays the authority. This crate reads nothing and writes
//! nothing: no Multica call, no lane slot, no job creation and no state file.
//! Everything the Python functions read arrives already loaded in the request:
//!
//! | request field | Python source |
//! | --- | --- |
//! | `policy` | `Registry/flow-stall-repair-policy.json`, already parsed |
//! | `files` | `STATE_DIR/work-queue-tick/ticks-<YYYY-MM>.jsonl`, already split into lines |
//! | `rows` | the list `ledger_rows()` returns, with `_at` |
//! | `issue` / `issues` | `issue list` rows for the open statuses |
//! | `open_ids` | `{i["id"] for i in issues}`, the ids the ranking calls open |
//!
//! `FlowRepair`'s inventory, lane slots, `create_job()` and the state file stay
//! in the Python wrapper.

use std::collections::BTreeSet;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod python_value;
mod stamp;

use python_value::{int_of, str_of, str_or_empty, strip, truthy};
pub use stamp::Stamp;

/// The job title a stall repair creates; such a job is never a stall source.
pub const TITLE_PREFIX: &str = "Stall repair: ";
/// Repair-child titles. A child of an open parent is the highest rank.
pub const CHILD_TITLE_PREFIXES: [&str; 2] = ["Review repair:", "Blocked repair:"];
/// Metadata flags that put an issue out of the stall worker's reach.
pub const PROTECTED_FLAGS: [&str; 7] = [
    "production_allowed",
    "release_allowed",
    "publish_allowed",
    "deploy_allowed",
    "requires_human_approval",
    "human_review_required",
    "human_verification_required",
];
/// The statuses `eligible()` considers at all.
pub const ELIGIBLE_STATUSES: [&str; 4] = ["backlog", "todo", "in_review", "blocked"];
/// Every reason `eligible()` can return, in its check order.
pub const SKIP_REASONS: [&str; 9] = [
    "status",
    "not_ai_owned",
    "standing_owner",
    "controller_job",
    "not_held",
    "protected_flag",
    "protected_scope",
    "needs_human",
    "recent_activity",
];
/// Titles that are not AI work: `^(release lane|publish|release|deploy)\b`.
pub const PROTECTED_TITLE_PREFIXES: [&str; 4] = ["release lane", "publish", "release", "deploy"];
/// Work only a person can do: `^本人|実機|physical device|manual qa`.
const HUMAN_TITLE_NEEDLES: [&str; 3] = ["実機", "physical device", "manual qa"];
const MICROS_PER_HOUR: f64 = 3_600_000_000.0;

/// `parse_time(value)`: the aware `datetime`, or `None` when Python cannot read
/// the value. `str(value)` is applied first, as `parse_time` does.
#[must_use]
pub fn parse_time(value: &Value) -> Option<Stamp> {
    Stamp::parse(&str_of(value).replace('Z', "+00:00"))
}

/// `load_policy()` over an in-memory policy document: the document is
/// returned unchanged once it passes validation.
///
/// `invalid_flow_stall_policy` and its `:<key>`/`:window` suffixes are the exact
/// Python reasons. A value `int()` rejects keeps CPython's message.
pub fn load_policy(policy: &Value) -> Result<Value, OpsError> {
    let document = policy
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("policy must be an object"))?;
    let invalid = |reason: &str| OpsError::failed(reason.to_owned());
    if !equals_int(document.get("schema_version"), 1) || !truthy(document.get("lanes")) {
        return Err(invalid("invalid_flow_stall_policy"));
    }
    for (key, ceiling) in [
        ("max_new_per_tick", 5_i64),
        ("max_open_jobs", 10),
        ("max_attempts_per_source", 3),
    ] {
        let value = document
            .get(key)
            .map_or(Ok(0), int_of)
            .map_err(OpsError::failed)?;
        if !(1..=ceiling).contains(&value) {
            return Err(invalid(&format!("invalid_flow_stall_policy:{key}")));
        }
    }
    // `policy.get(key, 0) < floor`: a missing key compares as `0` and returns the
    // window reason, while a present value that is not a number raises because
    // Python reaches `<` before `int()`.
    for (key, floor) in [("stall_minutes", 30.0), ("stale_hold_hours", 2.0)] {
        let value = document.get(key).map_or(Ok(0.0), number_of)?;
        if value < floor {
            return Err(invalid("invalid_flow_stall_policy:window"));
        }
    }
    Ok(Value::Object(document.clone()))
}

/// `ledger_rows()`: the two-month file selection and the `hours` window, over
/// supplied ledger lines.
///
/// `files` maps a ledger file name (`ticks-<YYYY-MM>.jsonl`) to its lines. A
/// month the caller did not supply is skipped, exactly as an unreadable file is
/// skipped by Python. A line that is not JSON is skipped; a row whose
/// `started_at` Python cannot read, or that falls before the window, is
/// dropped. Rows come back sorted by `_at` (the sort is stable, as Python's is).
pub fn ledger_rows(
    now: Stamp,
    files: &Map<String, Value>,
    hours: i64,
) -> Result<Vec<Value>, OpsError> {
    let earlier = now.shift_micros(-(i128::from(hours) * 3_600_000_000));
    let months: BTreeSet<String> = [month_key(now)?, month_key(earlier)?].into_iter().collect();
    let window = hours as f64 * MICROS_PER_HOUR;
    let mut rows: Vec<(i128, Value)> = Vec::new();
    for month in months {
        let name = format!("ticks-{month}.jsonl");
        let Some(value) = files.get(&name) else {
            continue;
        };
        let lines = value.as_array().ok_or_else(|| {
            OpsError::invalid_request(format!("{name} must be an array of lines"))
        })?;
        for line in lines {
            let line = line.as_str().ok_or_else(|| {
                OpsError::invalid_request(format!("{name} must hold string lines"))
            })?;
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let object = row
                .as_object()
                .ok_or_else(|| OpsError::failed("ledger row is not a JSON object"))?;
            let Some(stamp) = parse_time(object.get("started_at").unwrap_or(&Value::Null)) else {
                continue;
            };
            if (now.since(stamp) as f64) > window {
                continue;
            }
            let mut merged = object.clone();
            merged.insert("_at".to_owned(), Value::String(stamp.isoformat()));
            rows.push((stamp.instant(), Value::Object(merged)));
        }
    }
    rows.sort_by_key(|(instant, _)| *instant);
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

/// `flow_status()`: is AI work flowing?
///
/// `rows` is the `ledger_rows()` result in the order it returned, with `_at` as
/// an ISO timestamp. An empty ledger returns the `no_ledger` short circuit: tick
/// health owns a missing ledger, so this is not a stall.
pub fn flow_status(now: Stamp, rows: &[Value], stall_minutes: i64) -> Result<Value, OpsError> {
    if rows.is_empty() {
        return Ok(json!({ "stalled": false, "reason": "no_ledger" }));
    }
    let mut parsed: Vec<(Stamp, bool)> = Vec::with_capacity(rows.len());
    for row in rows {
        let object = row
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("rows must hold objects"))?;
        let at = object
            .get("_at")
            .and_then(Value::as_str)
            .and_then(Stamp::parse)
            .ok_or_else(|| OpsError::invalid_request("each row needs an ISO _at"))?;
        parsed.push((at, started_work(object)?));
    }
    let worked: Vec<Stamp> = parsed
        .iter()
        .filter(|(_, started)| *started)
        .map(|(at, _)| *at)
        .collect();
    let since = worked.last().copied().unwrap_or(parsed[0].0);
    let minutes = whole_minutes(now.since(since));
    let window = stall_minutes as f64 * 60.0 * 1_000_000.0;
    let ticks_in_window = parsed
        .iter()
        .filter(|(at, _)| (now.since(*at) as f64) <= window)
        .count();
    Ok(json!({
        "stalled": minutes >= stall_minutes,
        "minutes_without_work": minutes,
        "last_work_at": worked.last().map(|stamp| stamp.isoformat()),
        "ticks_in_window": ticks_in_window,
    }))
}

/// `started_work()`: normal flow only. A stall-repair or fanout row that only
/// records `flow_repair.dispatched` does not end the stall it is repairing.
fn started_work(row: &Map<String, Value>) -> Result<bool, OpsError> {
    if truthy(row.get("todo_started")) {
        return Ok(true);
    }
    let parallel = row.get("parallel_work");
    if !truthy(parallel) {
        return Ok(false);
    }
    let parallel = parallel
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::failed("parallel_work is not an object"))?;
    Ok(truthy(parallel.get("dispatched")))
}

/// `ai_owned()`: an explicit AI owner, or an agent-assigned row with no owner
/// recorded (older rows).
#[must_use]
pub fn ai_owned(issue: &Map<String, Value>) -> bool {
    if issue.get("assignee_type").and_then(Value::as_str) == Some("member") {
        return false;
    }
    let owner = str_or_empty(&metadata(issue, "work_owner", Value::Null)).to_lowercase();
    matches!(owner.as_str(), "ai" | "agent" | "multica")
        || (owner.is_empty() && issue.get("assignee_type").and_then(Value::as_str) == Some("agent"))
}

/// `eligible()`: the skip reason, or `None` when the stall worker may take the
/// source. The checks run in the Python order and return its exact reasons.
pub fn eligible(
    issue: &Map<String, Value>,
    now: Stamp,
    stale_hours: f64,
    exclude_agents: &[Value],
) -> Result<Option<&'static str>, OpsError> {
    let status = issue.get("status").and_then(Value::as_str);
    if !status.is_some_and(|status| ELIGIBLE_STATUSES.contains(&status)) {
        return Ok(Some("status"));
    }
    if !ai_owned(issue) {
        return Ok(Some("not_ai_owned"));
    }
    if let Some(assignee) = issue.get("assignee_id") {
        if exclude_agents
            .iter()
            .any(|excluded| python_equal(excluded, assignee))
        {
            return Ok(Some("standing_owner"));
        }
    }
    if truthy(Some(&metadata(issue, "scheduled_task_family", Value::Null)))
        || title_starts_with(issue, &["Queue ", TITLE_PREFIX])
    {
        return Ok(Some("controller_job"));
    }
    let reason = strip(&str_or_empty(&metadata(
        issue,
        "blocked_reason",
        Value::Null,
    )))
    .to_owned();
    if reason.is_empty() && status != Some("blocked") {
        return Ok(Some("not_held"));
    }
    let protected = PROTECTED_FLAGS
        .iter()
        .any(|key| str_or_empty(&metadata(issue, key, Value::Null)).to_lowercase() == "true");
    if protected {
        return Ok(Some("protected_flag"));
    }
    let title = title_of(issue);
    if protected_title(&title) {
        return Ok(Some("protected_scope"));
    }
    if human_title(&title) {
        return Ok(Some("needs_human"));
    }
    // Hold text is not matched, only the title: agents write negations like
    // "本人taskなし" there, and a real human blocker is handed to the owner by
    // the worker itself.
    let touched = activity(issue).and_then(parse_time);
    match touched {
        None => Ok(Some("recent_activity")),
        Some(stamp) => {
            if (now.since(stamp) as f64) < stale_hours * MICROS_PER_HOUR {
                Ok(Some("recent_activity"))
            } else {
                Ok(None)
            }
        }
    }
}

/// `rank()`: repair children of an open parent first (the parent moves too),
/// then PR work, then the rest; a child whose parent already closed is only
/// cleanup, so last. The timestamp breaks a tier tie.
#[must_use]
pub fn rank(issue: &Map<String, Value>, open_ids: &[Value]) -> (i64, Stamp) {
    let title = title_of(issue);
    let child = CHILD_TITLE_PREFIXES
        .iter()
        .any(|prefix| title.starts_with(prefix));
    let source = str_or_empty(&metadata(issue, "source_issue_id", Value::Null));
    let parent_open = open_ids
        .iter()
        .any(|id| id.as_str() == Some(source.as_str()));
    let tier = if child {
        if parent_open {
            0
        } else {
            3
        }
    } else if truthy(Some(&metadata(issue, "source_pr_url", Value::Null)))
        || truthy(Some(&metadata(issue, "pr_url", Value::Null)))
    {
        1
    } else {
        2
    };
    let touched = activity(issue).and_then(parse_time).unwrap_or(Stamp::MIN);
    (tier, touched)
}

/// `rank()` over a batch, in the order `sorted(candidates, key=rank)` produces:
/// each key, then the identifiers in that order. The sort is stable, as
/// Python's is.
#[must_use]
pub fn rank_all(issues: &[Map<String, Value>], open_ids: &[Value]) -> Value {
    let mut ordered: Vec<(i64, i128, usize)> = issues
        .iter()
        .enumerate()
        .map(|(index, issue)| {
            let (tier, touched) = rank(issue, open_ids);
            (tier, touched.instant(), index)
        })
        .collect();
    ordered.sort_by_key(|(tier, instant, index)| (*tier, *instant, *index));
    let keys: Vec<Value> = ordered
        .iter()
        .map(|(tier, _, index)| {
            let (_, touched) = rank(&issues[*index], open_ids);
            json!([tier, touched.isoformat()])
        })
        .collect();
    let order: Vec<Value> = ordered
        .iter()
        .map(|(_, _, index)| {
            issues[*index]
                .get("identifier")
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    json!({ "keys": keys, "order": order })
}

/// `title` as the Python functions read it: `str(issue.get("title") or "")`.
fn title_of(issue: &Map<String, Value>) -> String {
    str_or_empty(issue.get("title").unwrap_or(&Value::Null))
}

/// `str(issue.get("title") or "").startswith(prefixes)`.
fn title_starts_with(issue: &Map<String, Value>, prefixes: &[&str]) -> bool {
    let title = title_of(issue);
    prefixes.iter().any(|prefix| title.starts_with(prefix))
}

/// `parse_time(issue.get("last_activity_at") or issue.get("updated_at"))`.
fn activity(issue: &Map<String, Value>) -> Option<&Value> {
    issue
        .get("last_activity_at")
        .filter(|value| truthy(Some(value)))
        .or_else(|| issue.get("updated_at"))
}

/// `PROTECTED_TITLE.match(title)`: `^(release lane|publish|release|deploy)\b`.
///
/// The boundary is Python's: after a prefix that ends in a word character, the
/// next character must not be one. `released` and `deployment` are therefore
/// not protected, while `Release lane: ...`, `deploy` and `release notes` are.
fn protected_title(title: &str) -> bool {
    let lowered = title.to_lowercase();
    PROTECTED_TITLE_PREFIXES.iter().any(|prefix| {
        lowered
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.chars().next().is_none_or(|next| !is_word_char(next)))
    })
}

/// `HUMAN_TITLE.search(title)`.
fn human_title(title: &str) -> bool {
    let lowered = title.to_lowercase();
    lowered.starts_with("本人")
        || HUMAN_TITLE_NEEDLES
            .iter()
            .any(|needle| lowered.contains(needle))
}

/// Python's `\w`: an alphanumeric character or an underscore.
fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// `int(x // 60)` on `timedelta.total_seconds()`: floor, then truncate.
fn whole_minutes(delta_micros: i128) -> i64 {
    let seconds = delta_micros as f64 / 1_000_000.0;
    (seconds / 60.0).floor() as i64
}

fn month_key(stamp: Stamp) -> Result<String, OpsError> {
    let text = stamp.isoformat();
    text.get(..7)
        .map(str::to_owned)
        .ok_or_else(|| OpsError::failed("timestamp outside the formatted range"))
}

/// `value == target` for the numbers Python compares against `1`.
fn equals_int(value: Option<&Value>, target: i64) -> bool {
    match value {
        Some(Value::Bool(flag)) => i64::from(*flag) == target,
        Some(Value::Number(number)) => number.as_f64() == Some(target as f64),
        _ => false,
    }
}

/// The float a Python comparison uses; anything else raises, so the port returns
/// CPython's message.
fn number_of(value: &Value) -> Result<f64, OpsError> {
    match value {
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => Ok(number.as_f64().unwrap_or_default()),
        other => Err(OpsError::failed(format!(
            "'<' not supported between instances of '{}' and 'int'",
            python_type_name(other)
        ))),
    }
}

fn python_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `==` on the values Python's set membership compares.
fn python_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| python_equal(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| {
                    right
                        .get(key)
                        .is_some_and(|other| python_equal(value, other))
                })
        }
        _ => false,
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    ParseTime {
        value: Value,
    },
    LoadPolicy {
        policy: Value,
    },
    LedgerRows {
        now: String,
        files: Map<String, Value>,
        #[serde(default = "default_hours")]
        hours: i64,
    },
    FlowStatus {
        now: String,
        rows: Vec<Value>,
        #[serde(default = "default_stall_minutes")]
        stall_minutes: i64,
    },
    AiOwned {
        issue: Map<String, Value>,
    },
    Eligible {
        issue: Map<String, Value>,
        now: String,
        stale_hours: f64,
        #[serde(default)]
        exclude_agents: Vec<Value>,
    },
    Rank {
        issues: Vec<Map<String, Value>>,
        #[serde(default)]
        open_ids: Vec<Value>,
    },
}

const fn default_hours() -> i64 {
    72
}

const fn default_stall_minutes() -> i64 {
    60
}

/// Handle one request document; see `testdata/README.md` for the shapes.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request: Request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid operation or arguments"))?;
    match request {
        Request::ParseTime { value } => Ok(parse_time(&value)
            .map(|stamp| Value::String(stamp.isoformat()))
            .unwrap_or(Value::Null)),
        Request::LoadPolicy { policy } => load_policy(&policy),
        Request::LedgerRows { now, files, hours } => {
            Ok(Value::Array(ledger_rows(now_of(&now)?, &files, hours)?))
        }
        Request::FlowStatus {
            now,
            rows,
            stall_minutes,
        } => Ok(flow_status(now_of(&now)?, &rows, stall_minutes)?),
        Request::AiOwned { issue } => Ok(Value::Bool(ai_owned(&issue))),
        Request::Eligible {
            issue,
            now,
            stale_hours,
            exclude_agents,
        } => Ok(
            eligible(&issue, now_of(&now)?, stale_hours, &exclude_agents)?
                .map_or(Value::Null, |reason| Value::String(reason.to_owned())),
        ),
        Request::Rank { issues, open_ids } => Ok(rank_all(&issues, &open_ids)),
    }
}

fn now_of(text: &str) -> Result<Stamp, OpsError> {
    Stamp::parse(&text.replace('Z', "+00:00"))
        .ok_or_else(|| OpsError::invalid_request("now is not an ISO timestamp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(text: &str) -> Stamp {
        Stamp::parse(text).unwrap()
    }

    fn issue(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn held(hours: i64) -> Value {
        let now = stamp("2026-11-12T06:00:00+00:00");
        let touched = now.shift_micros(-(i128::from(hours) * 3_600_000_000));
        json!({
            "id": "id-synthetic",
            "identifier": "SYN-1",
            "status": "backlog",
            "title": "Synthetic held work",
            "assignee_type": "agent",
            "assignee_id": "agent-synthetic",
            "last_activity_at": touched.isoformat(),
            "metadata": {"work_owner": "ai", "blocked_reason": "Admission hold"},
        })
    }

    #[test]
    fn a_stall_repair_dispatch_does_not_end_the_stall() {
        let now = stamp("2026-11-12T06:00:00+00:00");
        let row = |minutes: i64, extra: Value| {
            let at = now.shift_micros(-i128::from(minutes) * 60_000_000);
            let mut map = extra.as_object().unwrap().clone();
            map.insert("_at".to_owned(), json!(at.isoformat()));
            Value::Object(map)
        };
        let rows = vec![
            row(200, json!({"todo_started": 1})),
            row(
                30,
                json!({"flow_repair": {"dispatched": [{}]}, "health": "stall_repair_dispatched"}),
            ),
        ];
        let status = flow_status(now, &rows, 60).unwrap();
        assert_eq!(status["stalled"], json!(true));
        assert_eq!(status["minutes_without_work"], json!(200));
    }

    #[test]
    fn the_stall_threshold_is_inclusive() {
        let now = stamp("2026-11-12T06:00:00+00:00");
        let row = |minutes: i64| {
            let at = now.shift_micros(-i128::from(minutes) * 60_000_000);
            json!({ "todo_started": 1, "_at": at.isoformat() })
        };
        let just_below = flow_status(now, &[row(59)], 60).unwrap();
        assert_eq!(just_below["stalled"], json!(false));
        assert_eq!(just_below["minutes_without_work"], json!(59));
        let at = flow_status(now, &[row(60)], 60).unwrap();
        assert_eq!(at["stalled"], json!(true));
        assert_eq!(
            flow_status(now, &[], 60).unwrap(),
            json!({"stalled": false, "reason": "no_ledger"})
        );
    }

    #[test]
    fn eligibility_order_and_reasons_are_preserved() {
        let now = stamp("2026-11-12T06:00:00+00:00");
        let stale = 6.0;
        let eligible_issue = issue(held(24));
        assert_eq!(eligible(&eligible_issue, now, stale, &[]), Ok(None));
        let cases = [
            (json!({"status": "in_progress"}), "status"),
            (json!({"assignee_type": "member"}), "not_ai_owned"),
            (json!({"blocked_reason": ""}), "not_held"),
            (json!({"production_allowed": true}), "protected_flag"),
            (json!({"title": "Release lane: publish"}), "protected_scope"),
            (json!({"title": "deploy"}), "protected_scope"),
            (json!({"title": "実機で確認"}), "needs_human"),
        ];
        for (patch, expected) in cases {
            let mut candidate = held(24);
            for (key, value) in patch.as_object().unwrap() {
                if key == "blocked_reason" {
                    candidate["metadata"][key] = value.clone();
                } else if matches!(key.as_str(), "title" | "status" | "assignee_type") {
                    candidate[key] = value.clone();
                } else {
                    candidate["metadata"][key] = value.clone();
                }
            }
            assert_eq!(
                eligible(&issue(candidate), now, stale, &[]),
                Ok(Some(expected)),
                "{patch}"
            );
        }
        let mut recent = held(2);
        assert_eq!(
            eligible(&issue(recent.clone()), now, stale, &[]),
            Ok(Some("recent_activity"))
        );
        recent["last_activity_at"] = json!(held(24)["last_activity_at"].clone());
        let exclude = vec![json!("agent-synthetic")];
        assert_eq!(
            eligible(&issue(recent), now, stale, &exclude),
            Ok(Some("standing_owner"))
        );
    }

    #[test]
    fn a_protected_word_inside_a_longer_word_is_not_protected() {
        assert!(protected_title("deploy"));
        assert!(protected_title("Release lane: publish managed OSS bumps"));
        assert!(protected_title("release notes"));
        assert!(protected_title("publish the adapter"));
        assert!(!protected_title("Deployment window"));
        assert!(!protected_title("Redeploy the adapter documentation"));
        assert!(!protected_title("deployed report"));
        assert!(!protected_title("deployment notes for the release lane"));
        assert!(!protected_title("published artifacts"));
        assert!(!protected_title("releases"));
        // `_` is a Python word character, so it is not a boundary either.
        assert!(!protected_title("deploy_notes"));
    }

    #[test]
    fn ranking_tiers_and_the_tie_break_follow_python() {
        let open_ids = vec![json!("id-parent")];
        let child_open = issue(json!({
            "identifier": "SYN-2",
            "title": "Review repair: SYN-1 abc",
            "metadata": {"source_issue_id": "id-parent"},
            "last_activity_at": "2026-11-12T05:00:00+00:00",
        }));
        let child_closed = issue(json!({
            "identifier": "SYN-3",
            "title": "Blocked repair: SYN-9 abc",
            "metadata": {"source_issue_id": "id-closed"},
            "last_activity_at": "2026-11-12T04:00:00+00:00",
        }));
        let pr = issue(json!({
            "identifier": "SYN-4",
            "title": "Plain work with a PR",
            "metadata": {"pr_url": "https://example.invalid/pull/1"},
            "last_activity_at": "2026-11-12T03:00:00+00:00",
        }));
        let plain = issue(json!({
            "identifier": "SYN-5",
            "title": "Plain work",
            "last_activity_at": "2026-11-12T02:00:00+00:00",
        }));
        let plain_untouched = issue(json!({"identifier": "SYN-6", "title": "No activity"}));
        let issues = vec![
            child_closed.clone(),
            plain.clone(),
            pr.clone(),
            child_open.clone(),
            plain_untouched,
        ];
        let ranked = rank_all(&issues, &open_ids);
        assert_eq!(
            ranked["keys"],
            json!([
                [0, "2026-11-12T05:00:00+00:00"],
                [1, "2026-11-12T03:00:00+00:00"],
                [2, "0001-01-01T00:00:00+00:00"],
                [2, "2026-11-12T02:00:00+00:00"],
                [3, "2026-11-12T04:00:00+00:00"],
            ])
        );
        assert_eq!(
            ranked["order"],
            json!(["SYN-2", "SYN-4", "SYN-6", "SYN-5", "SYN-3"])
        );
    }

    #[test]
    fn the_ledger_takes_two_months_and_spends_a_72_hour_window() {
        let now = stamp("2026-11-02T06:00:00+00:00");
        let mut files = Map::new();
        files.insert(
            "ticks-2026-11.jsonl".to_owned(),
            json!([
                "{\"started_at\":\"2026-11-02T05:00:00Z\"}",
                "{\"started_at\":\"2026-10-30T07:00:00Z\"}",
                "{\"started_at\":\"2026-10-29T06:00:00Z\"}",
                "not json",
                "{\"started_at\":\"not a timestamp\"}"
            ]),
        );
        files.insert(
            "ticks-2026-10.jsonl".to_owned(),
            json!(["{\"started_at\":\"2026-11-01T12:00:00Z\"}"]),
        );
        files.insert(
            "ticks-2026-09.jsonl".to_owned(),
            json!(["{\"started_at\":\"2026-10-31T00:00:00Z\"}"]),
        );
        let rows = ledger_rows(now, &files, 72).unwrap();
        let started: Vec<&str> = rows
            .iter()
            .map(|row| row["started_at"].as_str().unwrap())
            .collect();
        assert_eq!(
            started,
            vec![
                "2026-10-30T07:00:00Z",
                "2026-11-01T12:00:00Z",
                "2026-11-02T05:00:00Z"
            ]
        );
    }
}
