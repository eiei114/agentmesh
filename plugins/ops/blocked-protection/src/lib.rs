//! Offline port of `blocked.py::protected_reason`. No recovery actions are produced.

use std::borrow::Cow;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};

mod python_word;

const FLAGS: &[(&str, &str)] = &[
    ("production_allowed", "protected:production_allowed"),
    ("release_allowed", "protected:release_allowed"),
    ("publish_allowed", "protected:publish_allowed"),
    ("deploy_allowed", "protected:deploy_allowed"),
    (
        "requires_human_approval",
        "protected:requires_human_approval",
    ),
    ("human_review_required", "protected:human_review_required"),
    (
        "risk_confirmation_required",
        "protected:risk_confirmation_required",
    ),
    ("risk_selected", "protected:risk_selected"),
    ("breaking_change", "protected:breaking_change"),
    ("security_sensitive", "protected:security_sensitive"),
    (
        "human_verification_required",
        "protected:human_verification_required",
    ),
];

const DEPENDENCY_CODES: &[&str] = &[
    "blocked_dependency",
    "dependency_blocked",
    "waiting_for_dependency",
];
const REVIEW_CODES: &[&str] = &[
    "ci_failed",
    "checks_failed",
    "verification_failed",
    "missing_verification",
    "review_changes_requested",
];
const SEEDED_PREFIXES: &[&str] = &[
    "pi-sdk-rollout:",
    "maintenance-quality-patrol:",
    "blocked-oss-repair:",
];
const TITLE_BLOCK_HINTS: &[&str] = &[
    "pending human input",
    "waiting on human",
    "needs decision",
    "pending approval",
    "requires human approval",
    "human confirmation",
    "unclear decision",
    "保留（人間確認）",
    "人間確認待ち",
    "承認待ち",
    "要判断",
];
const BLOCKER_HINTS: &[&str] = &[
    "human",
    "manual approval",
    "credential",
    "secret",
    "billing",
    "license decision",
    "publish",
    "deploy",
    "release approval",
    "人間",
    "認証",
    "承認",
    "課金",
];

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(num) => num.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(entries) => !entries.is_empty(),
    }
}

fn text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(s) => Cow::Borrowed(s),
        _ if !truthy(value) => Cow::Borrowed(""),
        _ => Cow::Owned(value.to_string()),
    }
}

fn protected_title(title: &str) -> bool {
    TITLE_BLOCK_HINTS.iter().any(|hint| title.contains(hint))
        || ["publish", "release", "deploy"].iter().any(|verb| {
            title.strip_prefix(verb).is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|ch| !python_word::is_word(ch))
            })
        })
}

/// Classify one issue, in the Python check order. `None` means no protection
/// matched, not that any recovery action is authorized.
pub fn protected_reason(issue: &Map<String, Value>) -> Result<Option<String>, OpsError> {
    let get = |key| metadata(issue, key, Value::Null);
    let reason = |code: &str| Ok(Some(code.to_owned()));

    if issue.get("status").and_then(Value::as_str) != Some("blocked") {
        return reason("not_blocked");
    }
    if get("scheduled_task_family") == "parallel-queue-worker-v1" {
        return reason("administrative_queue_worker_not_source");
    }
    let owner = get("work_owner");
    if owner.is_array() || owner.is_object() {
        return Err(OpsError::invalid_request("work_owner must be a scalar"));
    }
    if !matches!(owner.as_str(), Some("ai" | "multica"))
        || issue.get("assignee_type").and_then(Value::as_str) == Some("member")
    {
        return reason("not_ai_owned");
    }
    for (key, code) in FLAGS {
        if text(&get(key)).eq_ignore_ascii_case("true") {
            return reason(code);
        }
    }
    if get("pr_allowed").as_bool() == Some(false) {
        return reason("pr_not_allowed");
    }
    if SEEDED_PREFIXES
        .iter()
        .any(|prefix| text(&get("dedupe_key")).starts_with(prefix))
        && (get("verification_owner") != "agent"
            || get("pr_required").as_bool() != Some(true)
            || !truthy(&get("routed_agent")))
    {
        return reason("seeder_quarantine_incomplete");
    }
    if truthy(&get("sdk_wave_id")) && !truthy(&get("sdk_versions")) {
        return reason("sdk_versions_missing");
    }
    if issue
        .get("title")
        .is_some_and(|title| protected_title(&text(title).to_lowercase()))
    {
        return reason("protected_scope");
    }
    let wait = get("waiting_on");
    let blocker = format!("{} {}", text(&get("blocked_reason")), text(&wait)).to_lowercase();
    if BLOCKER_HINTS.iter().any(|hint| blocker.contains(hint)) {
        return reason("protected_blocker");
    }
    if truthy(&wait) {
        if wait.is_array() || wait.is_object() {
            return Err(OpsError::invalid_request(
                "nonempty waiting_on must be a scalar",
            ));
        }
        if !wait
            .as_str()
            .is_some_and(|code| DEPENDENCY_CODES.contains(&code) || REVIEW_CODES.contains(&code))
        {
            return reason("unknown_waiting_on");
        }
    }
    Ok(None)
}

/// Classify a single JSON issue object and return a JSON reason string or null.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let issue = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an issue object"))?;
    Ok(protected_reason(issue)?.map_or(Value::Null, Value::String))
}
