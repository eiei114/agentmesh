//! Offline port of `blocked.py::protected_reason` and `blocked.py::fingerprint`.
//! No recovery actions are produced.

use std::borrow::Cow;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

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

const FINGERPRINT_KEYS: &[&str] = &[
    "work_owner",
    "pr_allowed",
    "blocked_reason",
    "waiting_on",
    "blocked_by_issue_ids",
    "blocked_by_local",
    "sdk_wave_id",
    "sdk_versions",
    "sdk_baseline_issue_id",
    "task_kind",
];

/// Python `json.dumps(value, sort_keys=True, ensure_ascii=False)`: default
/// separators (`, ` and `: `), sorted keys, non-ASCII text left as is.
fn python_dumps(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number_text(number)),
        Value::String(text) => python_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                python_dumps(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            out.push('{');
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort();
            for (index, key) in keys.into_iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                python_string(key, out);
                out.push_str(": ");
                python_dumps(&fields[key], out);
            }
            out.push('}');
        }
    }
}

fn python_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            control if control < ' ' => {
                out.push_str(&format!("\\u{:04x}", u32::from(control)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

fn number_text(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        value.to_string()
    } else if let Some(value) = number.as_u64() {
        value.to_string()
    } else {
        python_float_repr(number.as_f64().unwrap_or(f64::NAN))
    }
}

/// Shortest round-trip digits as `d.ddde<exp>`. Python picks, among the
/// shortest strings that round-trip, the one closest to the true value, which
/// is the correctly rounded decimal at the smallest sufficient precision. Rust's
/// `{:e}` can break such ties differently, so search precisions explicitly.
fn shortest_scientific(value: f64) -> String {
    for precision in 0..=16 {
        let candidate = format!("{value:.precision$e}");
        if candidate.parse::<f64>().is_ok_and(|back| back == value) {
            return candidate;
        }
    }
    format!("{value:e}")
}

/// Python `repr(float)`: shortest round-trip digits, fixed notation for
/// decimal exponents -4..=15 and `e+XX` notation outside it.
fn python_float_repr(value: f64) -> String {
    let mut out = String::new();
    if value.is_sign_negative() {
        out.push('-');
    }
    let scientific = shortest_scientific(value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    let point = exponent + 1;
    if (-3..=16).contains(&point) {
        if point <= 0 {
            out.push_str("0.");
            out.push_str(&"0".repeat(point.unsigned_abs() as usize));
            out.push_str(&digits);
        } else if point as usize >= digits.len() {
            out.push_str(&digits);
            out.push_str(&"0".repeat(point as usize - digits.len()));
            out.push_str(".0");
        } else {
            out.push_str(&digits[..point as usize]);
            out.push('.');
            out.push_str(&digits[point as usize..]);
        }
        return out;
    }
    out.push_str(&digits[..1]);
    if digits.len() > 1 {
        out.push('.');
        out.push_str(&digits[1..]);
    }
    out.push('e');
    let exponent = point - 1;
    out.push(if exponent < 0 { '-' } else { '+' });
    if exponent.unsigned_abs() < 10 {
        out.push('0');
    }
    out.push_str(&exponent.unsigned_abs().to_string());
    out
}

/// The 24-hex-character recovery fingerprint of one blocked issue.
///
/// `runs` is reduced to `{id, status}` for its first three entries; every other
/// input is hashed as given. A missing `id` is an `invalid_request`.
pub fn fingerprint(
    issue: &Map<String, Value>,
    dependencies: &Value,
    runs: &[Value],
    prs: &Value,
) -> Result<String, OpsError> {
    let id = issue
        .get("id")
        .ok_or_else(|| OpsError::invalid_request("issue.id is required"))?;
    let field = |key: &str| issue.get(key).cloned().unwrap_or(Value::Null);
    let mut meta = Map::new();
    for key in FLAGS
        .iter()
        .map(|(flag, _)| *flag)
        .chain(FINGERPRINT_KEYS.iter().copied())
    {
        meta.insert(key.to_owned(), metadata(issue, key, Value::Null));
    }
    let mut reduced = Vec::new();
    for run in runs.iter().take(3) {
        let run = run
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("runs entries must be objects"))?;
        let mut item = Map::new();
        item.insert(
            "id".to_owned(),
            run.get("id").cloned().unwrap_or(Value::Null),
        );
        item.insert(
            "status".to_owned(),
            run.get("status").cloned().unwrap_or(Value::Null),
        );
        reduced.push(Value::Object(item));
    }
    let mut value = Map::new();
    value.insert("id".to_owned(), id.clone());
    value.insert("project".to_owned(), field("project_id"));
    value.insert("status".to_owned(), field("status"));
    value.insert("title".to_owned(), field("title"));
    value.insert("description".to_owned(), field("description"));
    value.insert("assignee".to_owned(), field("assignee_id"));
    value.insert("assignee_type".to_owned(), field("assignee_type"));
    value.insert("metadata".to_owned(), Value::Object(meta));
    value.insert("deps".to_owned(), dependencies.clone());
    value.insert("runs".to_owned(), Value::Array(reduced));
    value.insert("prs".to_owned(), prs.clone());
    let mut text = String::new();
    python_dumps(&Value::Object(value), &mut text);
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(hex[..24].to_owned())
}

fn fingerprint_request(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = request
        .get("issue")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
    let required = |key: &str| {
        request
            .get(key)
            .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))
    };
    let dependencies = required("dependencies")?;
    let prs = required("prs")?;
    let runs = required("runs")?
        .as_array()
        .ok_or_else(|| OpsError::invalid_request("runs must be an array"))?;
    fingerprint(issue, dependencies, runs, prs).map(Value::String)
}

/// Handle one request.
///
/// `{"op": "fingerprint", "issue", "dependencies", "runs", "prs"}` returns the
/// fingerprint string. `{"op": "protected_reason", "issue"}` and, as before, a
/// bare issue object return the protection reason string or null.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an issue object"))?;
    match object.get("op").and_then(Value::as_str) {
        Some("fingerprint") => fingerprint_request(object),
        Some("protected_reason") => {
            let issue = object
                .get("issue")
                .and_then(Value::as_object)
                .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
            Ok(protected_reason(issue)?.map_or(Value::Null, Value::String))
        }
        _ => Ok(protected_reason(object)?.map_or(Value::Null, Value::String)),
    }
}
