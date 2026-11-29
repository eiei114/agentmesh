//! Offline capability inference. The caller supplies the normalized issue and
//! an in-memory registry; this crate does not select agents or load live data.

use std::collections::BTreeSet;

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};

const INTERACTION_TITLE_HINTS: &[&str] = &[
    "daily interaction",
    "interaction task factory",
    "interaction gap",
    "dogfood",
    "ui dogfood",
];
const BROWSER_BODY_HINTS: &[&str] = &[
    "browser sample",
    "dogfood interaction",
    "actual dogfood",
    "ui interaction",
    "tauri interaction",
    "desktop ui",
];
const VIDEO_HINTS: &[&str] = &["video render", "multimodal", "mp4", "screen recording"];

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

fn python_float_text(value: f64) -> String {
    // Find the shortest round-tripping digit count. Reformat at that precision
    // to use ties-to-even, as Python does when two shortest decimals are equally close.
    let shortest = format!("{value:e}");
    let (mantissa, _) = shortest.split_once('e').expect("finite scientific format");
    let precision = mantissa.split_once('.').map_or(0, |(_, tail)| tail.len());
    let rounded = format!("{value:.precision$e}");
    let (mantissa, exponent) = rounded.split_once('e').expect("finite scientific format");
    let exponent: isize = exponent.parse().expect("numeric exponent");

    if (-4..16).contains(&exponent) {
        // Python keeps .0 for whole-valued floats in fixed notation.
        let decimals = precision.saturating_add_signed(-exponent).max(1);
        format!("{value:.decimals$}")
    } else {
        format!("{mantissa}e{exponent:+03}")
    }
}

// Python str() for normalized scalar tokens. Containers are not match tokens.
fn scalar_text(value: &Value) -> Option<String> {
    Some(match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) if number.is_f64() => python_float_text(number.as_f64()?),
        Value::Number(number) => number.to_string(),
        _ => return None,
    })
}

fn nonempty_text(value: &Value) -> String {
    if truthy(value) {
        scalar_text(value).unwrap_or_default()
    } else {
        String::new()
    }
}

fn as_capability_set(value: &Value) -> BTreeSet<String> {
    match value {
        Value::String(text) if !text.is_empty() => BTreeSet::from([text.clone()]),
        Value::Array(entries) => entries
            .iter()
            .filter_map(scalar_text)
            .filter(|entry| !entry.is_empty())
            .collect(),
        _ => BTreeSet::new(),
    }
}

fn rows(value: &Value) -> impl Iterator<Item = &Map<String, Value>> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

fn lookup_autopilot_inventory<'a>(
    title: &str,
    registry: &'a Value,
) -> Option<&'a Map<String, Value>> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let lowered = title.to_lowercase();
    rows(&registry["autopilot_inventory"]).find(|entry| {
        let label = entry
            .get("match_title")
            .map_or_else(String::new, nonempty_text);
        if label.is_empty() {
            return false;
        }
        let label = label.to_lowercase();
        lowered.contains(&label) || label.contains(&lowered)
    })
}

fn rule_matches(value: &Value, actual: &str) -> bool {
    match value {
        Value::Array(entries) => entries
            .iter()
            .filter_map(scalar_text)
            .any(|entry| entry == actual),
        Value::String(text) => {
            let mut chars = actual.chars();
            matches!((chars.next(), chars.next()), (Some(ch), None) if text.contains(ch))
        }
        Value::Object(entries) => entries.contains_key(actual),
        _ => false,
    }
}

/// Infer sorted, deduplicated capability labels from a normalized issue.
/// `description` is the body after frontmatter extraction, and `metadata`
/// contains already-decoded values rather than Multica's wire encodings.
pub fn infer_issue_required_capabilities(issue: &Value, registry: &Value) -> BTreeSet<String> {
    let metadata = &issue["metadata"];
    let explicit = as_capability_set(&metadata["required_capabilities"]);
    if !explicit.is_empty() {
        return explicit;
    }

    let mut required = BTreeSet::new();
    for rule in rows(&registry["issue_capability_rules"]) {
        let key = rule
            .get("match_metadata_key")
            .map_or_else(String::new, nonempty_text);
        let actual = nonempty_text(&metadata[key.as_str()]);
        if !actual.is_empty()
            && rule
                .get("match_values")
                .is_some_and(|values| rule_matches(values, &actual))
        {
            required.extend(
                rule.get("required_capabilities")
                    .map_or_else(BTreeSet::new, as_capability_set),
            );
        }
    }

    let title = issue["title"].as_str().unwrap_or_default().to_lowercase();
    let body = issue["description"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    let family = nonempty_text(&metadata["scheduled_task_family"]).to_lowercase();
    let project_key = nonempty_text(&metadata["project_key"]).to_lowercase();

    if INTERACTION_TITLE_HINTS
        .iter()
        .any(|hint| title.contains(hint))
        || body.contains("interaction task factory")
        || BROWSER_BODY_HINTS.iter().any(|hint| body.contains(hint))
        || (family.starts_with("synnoia") && family.contains("interaction"))
        || (project_key == "synnoia" && title.contains("interaction") && !title.contains("factory"))
    {
        required.insert("browser_ui".into());
    }
    if VIDEO_HINTS
        .iter()
        .any(|hint| title.contains(hint) || body.contains(hint))
    {
        required.insert("video_multimodal".into());
    }
    if family.starts_with("synnoia") && family.contains("capability") {
        required.extend(["text_only_control".into(), "external_research".into()]);
    }
    if truthy(&metadata["pr_required"])
        || matches!(
            metadata["task_kind"].as_str(),
            Some("implementation" | "pr_delivery" | "review_fix")
        )
    {
        required.insert("repository_implementation".into());
    }
    if let Some(caps) = lookup_autopilot_inventory(&title, registry)
        .and_then(|row| row.get("required_capabilities"))
    {
        required.extend(as_capability_set(caps));
    }

    required
}

/// Handle `{ "issue": {...}, "registry": {...} }` and return a JSON array.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let issue = &request["issue"];
    let registry = &request["registry"];
    if !issue.is_object() || !registry.is_object() {
        return Err(OpsError::invalid_request(
            "issue and registry must be objects",
        ));
    }
    for field in ["title", "description"] {
        if !issue[field].is_null() && !issue[field].is_string() {
            return Err(OpsError::invalid_request(format!(
                "issue.{field} must be a string"
            )));
        }
    }
    if !issue["metadata"].is_null() && !issue["metadata"].is_object() {
        return Err(OpsError::invalid_request(
            "issue.metadata must be an object",
        ));
    }
    Ok(Value::Array(
        infer_issue_required_capabilities(issue, registry)
            .into_iter()
            .map(Value::String)
            .collect(),
    ))
}
