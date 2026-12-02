//! Offline port of `NativeRecovery.member_resumes` from the vault's
//! `native-blocked-recovery.py`.
//!
//! The Python method decides which member markers a Windows sweeper may adopt
//! as repair-cycle resumes. It reads only the supplied status timeline and
//! comment list; it writes nothing, dispatches nothing and changes no gate.
//! Python stays authoritative for the controller until the owner switches it.
//!
//! Request shape:
//!
//! ```json
//! {"timeline": [...], "comments": [...]}
//! ```
//!
//! The result is the JSON array Python returns, one `{"event", "marker"}` pair
//! per accepted resume, in the order Python sorts them.

use std::borrow::Cow;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

mod stamp;

/// Prefix of a general recovery resume marker.
const RESUME: &str = "NATIVE_RECOVERY_RESUME ";
/// Prefix of a repair-cycle marker.
const CYCLE: &str = "NATIVE_REPAIR_CYCLE ";

/// One accepted resume: the member handoff and the marker it carried.
#[derive(Debug)]
struct Resume<'a> {
    event: &'a Value,
    marker: Value,
}

/// Handle one request document. See the crate README for the wire shape.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let timeline = request
        .get("timeline")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("timeline must be an array"))?;
    let comments = request
        .get("comments")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("comments must be an array"))?;
    ensure_objects(timeline, "timeline")?;
    ensure_objects(comments, "comments")?;
    member_resumes(timeline, comments).map(pairs)
}

/// The ported method itself: only member markers followed by member handoffs
/// delimit cycles.
fn member_resumes<'a>(
    timeline: &'a [Value],
    comments: &'a [Value],
) -> Result<Vec<Resume<'a>>, OpsError> {
    let mut result = Vec::new();
    for comment in comments {
        let prefix = if starts_with_marker(comment, RESUME) {
            RESUME
        } else if starts_with_marker(comment, CYCLE) {
            CYCLE
        } else {
            continue;
        };
        // Python checks the author first, so a non-member comment never reaches
        // the marker parse.
        if comment["author_type"] != json!("member") {
            continue;
        }
        let text = comment_text(comment);
        let marker = match serde_json::from_str::<Value>(&text[prefix.len()..]) {
            Ok(marker) => marker,
            Err(_) => continue,
        };
        let Some(marker) = accepted_marker(marker.clone())? else {
            continue;
        };
        let block_event = &marker["block_event"];
        let Some(at) = comment_timestamp(comment) else {
            continue;
        };
        // Python reads `details` through `.get(...).get(...)`; an entry whose
        // `details` is present but not an object raises `AttributeError`, which
        // the caller's `except (ValueError, KeyError, TypeError)` does not
        // catch. Reject the request instead of inventing a result.
        for event in timeline {
            if event["actor_type"] == json!("member") {
                ensure_details_object(event)?;
            }
        }
        // Python compares naive and aware values in one expression; the
        // `TypeError` it raises is caught with the marker errors and skips this
        // comment entirely. Short-circuit order matters: only an entry that
        // already passed the actor/status gates reaches the comparison.
        let mut events: Vec<&Value> = Vec::new();
        for candidate in timeline {
            match is_member_handoff(candidate, at) {
                Ok(Some(true)) => events.push(candidate),
                Ok(Some(false)) => {}
                // Python's falsy short circuit for an unparsable timestamp.
                Ok(None) => continue,
                // Python's `TypeError` for a naive/aware pair; the caller's
                // `except ... TypeError: continue` skips this comment.
                Err(()) => {
                    events.clear();
                    break;
                }
            }
        }
        let event = events
            .into_iter()
            .min_by(|left, right| compare_stamps(left, right));
        let block = block_status_change(timeline, block_event)?;
        let (Some(event), Some(block)) = (event, block) else {
            continue;
        };
        // Python compares these two `created_at` values as raw strings, so the
        // gate is textual, not chronological.
        let (Some(block_at), Some(comment_at)) = (
            block.get("created_at").and_then(Value::as_str),
            comment.get("created_at").and_then(Value::as_str),
        ) else {
            continue;
        };
        if block_at <= comment_at {
            result.push(Resume {
                event,
                marker: marker.clone(),
            });
        }
    }
    result.sort_by(|left, right| compare_stamps(left.event, right.event));
    Ok(result)
}

fn pairs(resumes: Vec<Resume<'_>>) -> Value {
    Value::Array(
        resumes
            .into_iter()
            .map(|resume| json!({ "event": resume.event, "marker": resume.marker }))
            .collect(),
    )
}

fn ensure_objects(entries: &[Value], field: &str) -> Result<(), OpsError> {
    if entries.iter().all(Value::is_object) {
        return Ok(());
    }
    Err(OpsError::invalid_request(format!(
        "{field} entries must be objects"
    )))
}

fn compare_stamps(left: &Value, right: &Value) -> std::cmp::Ordering {
    left.get("created_at")
        .and_then(Value::as_str)
        .cmp(&right.get("created_at").and_then(Value::as_str))
}

/// Python truthiness, used by `content or body or ""`.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `text(comment)`: the first truthy of `content`, `body`, then `""`.
fn comment_text(comment: &Value) -> Cow<'_, str> {
    ["content", "body"]
        .into_iter()
        .find_map(|key| truthy(comment.get(key)?).then(|| comment.get(key)))
        .flatten()
        .map_or(Cow::Borrowed(""), |value| python_str(value))
}

/// Python `str()` enough to keep marker detection exact: only a JSON string can
/// start with a marker prefix, so other values render as their JSON text.
fn python_str(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(text) => Cow::Borrowed(text),
        other => Cow::Owned(other.to_string()),
    }
}

fn starts_with_marker(comment: &Value, prefix: &str) -> bool {
    comment_text(comment).starts_with(prefix)
}

/// Python's marker gate: an object with an integer `cycle` of at least one,
/// `permitted_repairs == 2` and a truthy `block_event`.
///
/// `Ok(None)` is the `continue` Python takes for a rejected marker. A marker
/// number too large for 64 bits is rejected as a request error instead of
/// silently dropped: `json.loads` keeps such a literal as an `int`, while this
/// port would see an `f64` and could not tell it from a float Python rejects.
fn accepted_marker(marker: Value) -> Result<Option<Value>, OpsError> {
    let Some(object) = marker.as_object() else {
        return Ok(None);
    };
    for key in ["cycle", "permitted_repairs"] {
        let Some(value) = object.get(key).and_then(Value::as_number) else {
            continue;
        };
        if value.is_f64()
            && value
                .as_f64()
                .is_some_and(|number| number.abs() >= 2_f64.powi(63))
        {
            return Err(OpsError::invalid_request(format!(
                "marker {key} is outside the supported 64-bit integer range"
            )));
        }
    }
    if !object.get("cycle").is_some_and(is_python_int) {
        return Ok(None);
    }
    if !object
        .get("cycle")
        .and_then(Value::as_i64)
        .is_some_and(|cycle| cycle >= 1)
    {
        return Ok(None);
    }
    if !object.get("permitted_repairs").is_some_and(is_two) {
        return Ok(None);
    }
    if !object.get("block_event").is_some_and(truthy) {
        return Ok(None);
    }
    Ok(Some(marker))
}

/// `next((e for e in timeline if e["id"] == block_event and e["details"]["to"] == "blocked"), None)`.
///
/// Python reads `details` only after the id matched, so only a matching entry
/// can raise `AttributeError`, and a later entry with the same id is still
/// considered when the earlier one moved to another status.
fn block_status_change<'a>(
    timeline: &'a [Value],
    block_event: &Value,
) -> Result<Option<&'a Value>, OpsError> {
    for entry in timeline {
        if entry.get("id") != Some(block_event) {
            continue;
        }
        ensure_details_object(entry)?;
        if status_to(entry) == Some("blocked") {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

/// `type(value) is int` over a JSON number: `true` is a bool and `1.0` a float.
fn is_python_int(value: &Value) -> bool {
    value
        .as_number()
        .is_some_and(|number| number.is_i64() || number.is_u64())
}

/// `value != 2` under Python's numeric comparison, where `2.0 == 2`.
fn is_two(value: &Value) -> bool {
    value
        .as_number()
        .map(|number| number.as_f64() == Some(2.0))
        .unwrap_or(false)
}

fn status_to(event: &Value) -> Option<&str> {
    event
        .get("details")
        .and_then(|details| details.get("to"))
        .and_then(Value::as_str)
}

fn details_from(event: &Value) -> Option<&str> {
    event
        .get("details")
        .and_then(|details| details.get("from"))
        .and_then(Value::as_str)
}

/// An entry Python would fail on while building its handoff filter.
///
/// `e.get("details", {}).get("from")` raises `AttributeError` when `details`
/// exists but is not an object, and that error is not caught. Such a request is
/// rejected rather than answered, so no decision is invented.
fn ensure_details_object(event: &Value) -> Result<(), OpsError> {
    match event.get("details") {
        None | Some(Value::Object(_)) => Ok(()),
        Some(_) => Err(OpsError::invalid_request(
            "timeline details must be an object",
        )),
    }
}

/// `at and lane_health.parse(e.created_at) and parse >= at`.
///
/// `Ok(None)` is Python's falsy short circuit (unparsable timestamp) and
/// `Err(())` is the `TypeError` Python raises when one value is naive and the
/// other aware, which aborts this comment's evaluation.
fn is_member_handoff(event: &Value, at: stamp::Stamp) -> Result<Option<bool>, ()> {
    if event["actor_type"] != json!("member") || details_from(event) != Some("blocked") {
        return Ok(Some(false));
    }
    if status_to(event) != Some("todo") {
        return Ok(Some(false));
    }
    let Some(raw) = event.get("created_at") else {
        return Ok(None);
    };
    let Some(event_at) = stamp::parse(python_str(raw).as_ref()) else {
        return Ok(None);
    };
    event_at.at_or_after(at).map(Some).ok_or(())
}

fn comment_timestamp(comment: &Value) -> Option<stamp::Stamp> {
    let raw = comment.get("created_at")?;
    stamp::parse(python_str(raw).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(content: &str, at: &str, author: &str) -> Value {
        json!({"id": "c1", "author_type": author, "created_at": at, "content": content})
    }

    fn event(id: &str, actor: &str, at: &str, from: &str, to: &str) -> Value {
        json!({
            "id": id,
            "actor_type": actor,
            "created_at": at,
            "details": {"from": from, "to": to},
        })
    }

    fn marker(cycle: Value) -> String {
        format!(r#"{{"cycle":{cycle},"block_event":"block-1","permitted_repairs":2}}"#)
    }

    #[test]
    fn accepts_both_prefixes() {
        for prefix in [RESUME, CYCLE] {
            let timeline = vec![
                event(
                    "block-1",
                    "agent",
                    "2026-11-18T12:00:00+00:00",
                    "started_2",
                    "blocked",
                ),
                event(
                    "handoff-1",
                    "member",
                    "2026-11-18T13:00:00+00:00",
                    "blocked",
                    "todo",
                ),
            ];
            let comments = vec![comment(
                &format!("{prefix}{}", marker(json!(1))),
                "2026-11-18T12:30:00+00:00",
                "member",
            )];
            let resumes = member_resumes(&timeline, &comments).unwrap();
            assert_eq!(resumes.len(), 1, "{prefix}");
            assert_eq!(resumes[0].event["id"], "handoff-1");
            assert_eq!(resumes[0].marker["cycle"], 1);
        }
    }

    #[test]
    fn keeps_the_requested_ordering_rules() {
        let timeline = vec![
            event(
                "block-1",
                "agent",
                "2026-11-18T12:00:00+00:00",
                "started_2",
                "blocked",
            ),
            event(
                "handoff-1",
                "member",
                "2026-11-18T12:29:59+00:00",
                "blocked",
                "todo",
            ),
        ];
        let comments = vec![comment(
            &format!("{RESUME}{}", marker(json!(1))),
            "2026-11-18T12:30:00+00:00",
            "member",
        )];
        assert!(member_resumes(&timeline, &comments).unwrap().is_empty());
    }

    #[test]
    fn rejects_markers_python_rejects() {
        for cycle in [json!(0), json!(1.0), json!(true), json!("1")] {
            let timeline = vec![
                event(
                    "block-1",
                    "agent",
                    "2026-11-18T12:00:00+00:00",
                    "started_2",
                    "blocked",
                ),
                event(
                    "handoff-1",
                    "member",
                    "2026-11-18T13:00:00+00:00",
                    "blocked",
                    "todo",
                ),
            ];
            let comments = vec![comment(
                &format!("{RESUME}{}", marker(cycle.clone())),
                "2026-11-18T12:30:00+00:00",
                "member",
            )];
            assert!(
                member_resumes(&timeline, &comments).unwrap().is_empty(),
                "{cycle}"
            );
        }
    }

    #[test]
    fn rejects_a_non_object_request_entry() {
        let timeline = vec![json!("blocked")];
        let err = handle(json!({"timeline": timeline, "comments": []})).unwrap_err();
        assert_eq!(err.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
    }

    #[test]
    fn rejects_details_python_would_crash_on() {
        let timeline = vec![json!({
            "id": "handoff-1",
            "actor_type": "member",
            "created_at": "2026-11-18T13:00:00+00:00",
            "details": "todo",
        })];
        let comments = vec![comment(
            &format!("{RESUME}{}", marker(json!(1))),
            "2026-11-18T12:30:00+00:00",
            "member",
        )];
        let err = member_resumes(&timeline, &comments).unwrap_err();
        assert_eq!(err.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
        assert!(err.message.contains("details"), "{err}");
    }
}
