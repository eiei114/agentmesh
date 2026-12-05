//! Weekly-portfolio supersede decisions ported from `autopilot_common.py`.
//!
//! This is the decision core only. `apply_supersede_reconcile` and
//! `reconcile_superseded_weekly_portfolio_issues` perform the Multica writes and
//! stay in the vault wrapper: nothing here reads a file, calls Multica, or
//! mutates an issue. The request carries the issue rows and the injected `now`,
//! and the handler returns the action list a shadow comparison can diff against
//! Python as plain JSON.
//!
//! The issue metadata decoding is `agentmesh_ops_autopilot_common::metadata`,
//! the port of the same helper these functions call, so a packed or nested
//! `metadata` value is read exactly as it is there.

use std::collections::HashMap;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// `scheduled_task_family` every weekly-portfolio issue carries.
pub const PORTFOLIO_CLEANUP_FAMILY: &str = "weekly-portfolio-maintenance";

/// Statuses already past: such an issue is never superseded, and it never counts
/// as its scope's latest week.
const TERMINAL_STATUSES: [&str; 6] = [
    "done",
    "completed",
    "cancelled",
    "canceled",
    "closed",
    "archived",
];

/// Statuses a supersede action may close.
const OPEN_STATUSES: [&str; 2] = ["todo", "backlog"];

/// One supersede decision: close `issue_id` as `done`.
///
/// [`Action::to_json`] is the dict Python appends to its action list, so the
/// field names and the nested `metadata` block are the Python dict keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// Multica issue ID to close.
    pub issue_id: String,
    /// Issue identifier, or the issue ID when the identifier is empty.
    pub issue_key: String,
    /// Status to set; always `done`.
    pub set_status: String,
    /// Why the issue is closed; always `superseded_by_newer_week`.
    pub reason: String,
    /// The injected observation time, exactly as the caller passed it.
    pub superseded_at: String,
    /// The newest week of the issue's scope.
    pub superseded_by_week: String,
    /// The human-readable supersede note.
    pub superseded_reason: String,
}

impl Action {
    /// The JSON object Python returns for this action.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "issue_id": self.issue_id,
            "issue_key": self.issue_key,
            "set_status": self.set_status,
            "reason": self.reason,
            "metadata": {
                "superseded_at": self.superseded_at,
                "superseded_by_week": self.superseded_by_week,
                "superseded_reason": self.superseded_reason,
            },
        })
    }
}

/// Trim like Python's `str.strip`, including the ASCII information separators.
fn strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

/// `YYYY-Wnn` over ASCII digits, with no trimming of its own.
///
/// Python's `\d` also accepts non-ASCII decimal digits; a week written with
/// those is not a week here.
fn iso_week_parts(text: &str) -> Option<(u32, u32)> {
    let bytes = text.as_bytes();
    if bytes.len() != 8 || bytes[4] != b'-' || bytes[5] != b'W' {
        return None;
    }
    Some((ascii_number(&bytes[0..4])?, ascii_number(&bytes[6..8])?))
}

fn ascii_number(bytes: &[u8]) -> Option<u32> {
    let mut value = 0_u32;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Some(value)
}

/// Split `<family>:<scope>:<week>` into its three parts.
///
/// The key is trimmed first, then matched in full: family and scope are
/// non-empty and contain no colon, so a key with three or more colons or with a
/// week that is not `YYYY-Wnn` has no match. The family itself is not checked
/// against [`PORTFOLIO_CLEANUP_FAMILY`]; only [`portfolio_week_and_scope`] does
/// that.
#[must_use]
pub fn parse_portfolio_same_scope_key(key: &str) -> Option<(String, String, String)> {
    let text = strip(key);
    let (family_and_scope, week) = text.rsplit_once(':')?;
    iso_week_parts(week)?;
    let mut parts = family_and_scope.split(':');
    let (family, scope) = match (parts.next(), parts.next(), parts.next()) {
        (Some(family), Some(scope), None) if !family.is_empty() && !scope.is_empty() => {
            (family, scope)
        }
        _ => return None,
    };
    Some((family.to_owned(), scope.to_owned(), week.to_owned()))
}

/// Split `YYYY-Wnn` into `(year, week)` after trimming.
#[must_use]
pub fn parse_iso_week(week: &str) -> Option<(u32, u32)> {
    iso_week_parts(strip(week))
}

/// Order two ISO weeks: `-1` left is older, `1` left is newer, `0` otherwise.
///
/// A literal string comparison is not the rule. A side that is not a week makes
/// both sides incomparable, which returns `0` — neither side wins — so an
/// unparseable week can never be seen as older and superseded.
#[must_use]
pub fn compare_iso_weeks(left: &str, right: &str) -> i8 {
    let (Some(left), Some(right)) = (parse_iso_week(left), parse_iso_week(right)) else {
        return 0;
    };
    match left.cmp(&right) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// The `(scope, week)` of one weekly-portfolio issue.
///
/// The issue must carry `scheduled_task_family = "weekly-portfolio-maintenance"`.
/// The scope and week come from the explicit `scheduled_task_scope` and
/// `seed_week` metadata first; `same_scope_key` only fills in what is missing,
/// so explicit metadata always wins over the key's parts. An issue with no scope
/// or no week after that has none.
///
/// # Errors
///
/// A metadata value that is an array or an object is rejected rather than
/// rendered the way Python's `str()` would.
pub fn portfolio_week_and_scope(
    issue: &Map<String, Value>,
) -> Result<Option<(String, String)>, OpsError> {
    if metadata(issue, "scheduled_task_family", Value::Null).as_str()
        != Some(PORTFOLIO_CLEANUP_FAMILY)
    {
        return Ok(None);
    }
    let same_scope_key = metadata(issue, "same_scope_key", Value::Null);
    let mut scope = metadata(issue, "scheduled_task_scope", Value::Null);
    let mut week = metadata(issue, "seed_week", Value::Null);
    if python_truthy(&same_scope_key) {
        let key = python_str(&same_scope_key)?;
        if let Some((_, scope_from_key, week_from_key)) = parse_portfolio_same_scope_key(&key) {
            if !python_truthy(&scope) {
                scope = Value::String(scope_from_key);
            }
            if !python_truthy(&week) {
                week = Value::String(week_from_key);
            }
        }
    }
    if !python_truthy(&scope) || !python_truthy(&week) {
        return Ok(None);
    }
    Ok(Some((python_str(&scope)?, python_str(&week)?)))
}

/// The supersede action list for one observation of the open issues.
///
/// Terminal issues are skipped before grouping, so a `done` issue with a newer
/// week neither is superseded nor makes its scope's week the latest. Every
/// remaining issue is grouped by scope, the newest week per scope decides, and a
/// `todo`/`backlog` issue strictly older than it is closed. The result is sorted
/// by `issue_key`, stably, as Python's `list.sort` is.
///
/// `now` is the injected observation time and is copied into `superseded_at`
/// verbatim; the caller formats it exactly as the vault wrapper formats
/// `now_jst().isoformat()`.
///
/// # Errors
///
/// An entry of `issues` that is not a JSON object, and a status, id or
/// identifier that is an array or an object, are rejected.
pub fn collect_superseded_weekly_portfolio_actions(
    issues: &[Value],
    now: &str,
) -> Result<Vec<Action>, OpsError> {
    let mut scope_order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut latest_by_scope: HashMap<String, String> = HashMap::new();

    for issue in issues {
        let object = issue
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("issues[] must be a JSON object"))?;
        let status = issue_string(object, "status")?;
        if TERMINAL_STATUSES.contains(&status.as_str()) {
            continue;
        }
        let Some((scope, week)) = portfolio_week_and_scope(object)? else {
            continue;
        };
        let issue_id = issue_string(object, "id")?;
        let identifier = issue_string(object, "identifier")?;
        let issue_key = if identifier.is_empty() {
            issue_id.clone()
        } else {
            identifier
        };
        match latest_by_scope.get(&scope) {
            Some(previous) => {
                if compare_iso_weeks(previous, &week) < 0 {
                    latest_by_scope.insert(scope.clone(), week.clone());
                }
            }
            None => {
                latest_by_scope.insert(scope.clone(), week.clone());
                scope_order.push(scope.clone());
            }
        }
        grouped.entry(scope).or_default().push(Entry {
            week,
            issue_id,
            issue_key,
            status,
        });
    }

    let mut actions = Vec::new();
    for scope in &scope_order {
        let Some(latest_week) = latest_by_scope.get(scope) else {
            continue;
        };
        let Some(entries) = grouped.get(scope) else {
            continue;
        };
        for entry in entries {
            if !OPEN_STATUSES.contains(&entry.status.as_str()) {
                continue;
            }
            if compare_iso_weeks(&entry.week, latest_week) >= 0 {
                continue;
            }
            actions.push(Action {
                issue_id: entry.issue_id.clone(),
                issue_key: entry.issue_key.clone(),
                set_status: "done".to_owned(),
                reason: "superseded_by_newer_week".to_owned(),
                superseded_at: now.to_owned(),
                superseded_by_week: latest_week.clone(),
                superseded_reason: format!(
                    "older {PORTFOLIO_CLEANUP_FAMILY} week {} superseded by {latest_week}",
                    entry.week
                ),
            });
        }
    }
    actions.sort_by(|left, right| left.issue_key.cmp(&right.issue_key));
    Ok(actions)
}

struct Entry {
    week: String,
    issue_id: String,
    issue_key: String,
    status: String,
}

/// Handle one request document: `op` names the Python function, and the other
/// fields are its arguments.
///
/// | `op` | Request fields | Result |
/// | --- | --- | --- |
/// | `parse_portfolio_same_scope_key` | `key` | `[family, scope, week]` or `null` |
/// | `parse_iso_week` | `week` | `[year, week]` or `null` |
/// | `compare_iso_weeks` | `left`, `right` | `-1`, `0` or `1` |
/// | `portfolio_week_and_scope` | `issue` | `[scope, week]` or `null` |
/// | `collect_superseded_weekly_portfolio_actions` | `issues`, `now` | `{"actions": [...]}` |
///
/// # Errors
///
/// A request that is not a JSON object, an `op` the port does not have, an
/// argument of the wrong JSON type, and the rejections the individual functions
/// document.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "parse_portfolio_same_scope_key" => {
            let key = argument_string(object, "key")?;
            Ok(
                parse_portfolio_same_scope_key(&key)
                    .map_or(Value::Null, |(family, scope, week)| {
                        json!([family, scope, week])
                    }),
            )
        }
        "parse_iso_week" => Ok(parse_iso_week(&argument_string(object, "week")?)
            .map_or(Value::Null, |(year, week)| json!([year, week]))),
        "compare_iso_weeks" => Ok(json!(compare_iso_weeks(
            &argument_string(object, "left")?,
            &argument_string(object, "right")?,
        ))),
        "portfolio_week_and_scope" => {
            let issue = object
                .get("issue")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("issue must be a JSON object"))?;
            Ok(portfolio_week_and_scope(issue)?
                .map_or(Value::Null, |(scope, week)| json!([scope, week])))
        }
        "collect_superseded_weekly_portfolio_actions" => {
            let issues = object
                .get("issues")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("issues must be an array"))?;
            let now = object
                .get("now")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("now must be an ISO-8601 string"))?;
            let actions = collect_superseded_weekly_portfolio_actions(issues, now)?;
            Ok(json!({
                "actions": actions.iter().map(Action::to_json).collect::<Vec<_>>(),
            }))
        }
        _ => Err(OpsError::invalid_request(format!("unknown op: {op}"))),
    }
}

/// Python's `str(issue.get(key) or "")`.
fn issue_string(object: &Map<String, Value>, key: &str) -> Result<String, OpsError> {
    match object.get(key) {
        Some(value) if python_truthy(value) => python_str(value),
        _ => Ok(String::new()),
    }
}

/// Python's `str(argument or "")` for a request argument the op requires.
fn argument_string(object: &Map<String, Value>, key: &str) -> Result<String, OpsError> {
    let value = object
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))?;
    if python_truthy(value) {
        python_str(value)
    } else {
        Ok(String::new())
    }
}

/// Python truthiness for a JSON value.
fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
    }
}

/// Python's `str()` for the scalars a metadata value can hold.
///
/// `None` renders as `None` and the booleans as `True`/`False`. A float renders
/// with Python's `repr` only for the integers up to `1.0`; an exponent form is a
/// known difference, and no real metadata value is a float.
fn python_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(python_number(number)),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(
            "value must be a JSON scalar, not a non-empty array or object",
        )),
    }
}

fn python_number(number: &serde_json::Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    number
        .as_f64()
        .map_or_else(|| number.to_string(), |value| format!("{value:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(metadata: Value) -> Map<String, Value> {
        let mut object = Map::new();
        object.insert("metadata".to_owned(), metadata);
        object
    }

    #[test]
    fn unparseable_week_is_equal_not_older() {
        assert_eq!(compare_iso_weeks("2026-W3", "2026-W34"), 0);
        assert_eq!(compare_iso_weeks("2026-W34", "2026-W3"), 0);
        assert_eq!(compare_iso_weeks("2026-W32", "2026-W34"), -1);
        assert_eq!(compare_iso_weeks("2026-W34", "2026-W34"), 0);
    }

    #[test]
    fn same_scope_key_needs_exactly_three_parts() {
        assert_eq!(
            parse_portfolio_same_scope_key(" weekly-portfolio-maintenance:scope-a:2026-W32 "),
            Some((
                "weekly-portfolio-maintenance".to_owned(),
                "scope-a".to_owned(),
                "2026-W32".to_owned()
            ))
        );
        assert_eq!(parse_portfolio_same_scope_key("a:b:scope-a:2026-W01"), None);
        assert_eq!(parse_portfolio_same_scope_key(":scope-a:2026-W01"), None);
        assert_eq!(parse_portfolio_same_scope_key("family::2026-W01"), None);
        assert_eq!(
            parse_portfolio_same_scope_key("family:scope-a: 2026-W01"),
            None
        );
    }

    #[test]
    fn explicit_metadata_wins_over_the_key() {
        let mut issue = issue(json!({
            "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
            "scheduled_task_scope": "scope-b",
            "seed_week": "2026-W31",
            "same_scope_key": format!("{PORTFOLIO_CLEANUP_FAMILY}:scope-a:2026-W30"),
        }));
        issue.insert("id".to_owned(), json!("issue-1"));
        assert_eq!(
            portfolio_week_and_scope(&issue).unwrap(),
            Some(("scope-b".to_owned(), "2026-W31".to_owned()))
        );
    }

    #[test]
    fn terminal_issue_never_sets_the_latest_week() {
        let issues = vec![
            json!({
                "id": "issue-newer",
                "identifier": "AM-2026W40",
                "status": "done",
                "metadata": {
                    "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                    "scheduled_task_scope": "scope-a",
                    "seed_week": "2026-W40",
                },
            }),
            json!({
                "id": "issue-older",
                "identifier": "AM-2026W32",
                "status": "todo",
                "metadata": {
                    "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                    "scheduled_task_scope": "scope-a",
                    "seed_week": "2026-W32",
                },
            }),
        ];
        assert!(
            collect_superseded_weekly_portfolio_actions(&issues, "2026-08-22T09:30:00+09:00")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn actions_are_sorted_by_issue_key() {
        let issues = vec![
            json!({"id": "id-b", "identifier": "AM-B", "status": "todo", "metadata": {
                "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                "scheduled_task_scope": "scope-b",
                "seed_week": "2026-W32",
            }}),
            json!({"id": "id-b-new", "status": "todo", "metadata": {
                "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                "scheduled_task_scope": "scope-b",
                "seed_week": "2026-W34",
            }}),
            json!({"id": "id-a", "identifier": "AM-A", "status": "backlog", "metadata": {
                "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                "scheduled_task_scope": "scope-a",
                "seed_week": "2026-W32",
            }}),
            json!({"id": "id-a-new", "status": "todo", "metadata": {
                "scheduled_task_family": PORTFOLIO_CLEANUP_FAMILY,
                "scheduled_task_scope": "scope-a",
                "seed_week": "2026-W34",
            }}),
        ];
        let actions =
            collect_superseded_weekly_portfolio_actions(&issues, "2026-08-22T09:30:00+09:00")
                .unwrap();
        let keys: Vec<&str> = actions
            .iter()
            .map(|action| action.issue_key.as_str())
            .collect();
        assert_eq!(keys, ["AM-A", "AM-B"]);
        assert_eq!(
            actions[0].to_json(),
            json!({
                "issue_id": "id-a",
                "issue_key": "AM-A",
                "set_status": "done",
                "reason": "superseded_by_newer_week",
                "metadata": {
                    "superseded_at": "2026-08-22T09:30:00+09:00",
                    "superseded_by_week": "2026-W34",
                    "superseded_reason": "older weekly-portfolio-maintenance week 2026-W32 superseded by 2026-W34",
                },
            })
        );
    }
}
