//! Deterministic seed selection over caller-supplied policy, queue and counts.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::{json, Map, Value};

type Row = Map<String, Value>;

pub const DEFAULT_DEPTH: i64 = 3;
pub const SEEDS_PER_PROJECT_MAX: i64 = 3;
pub const RETIRED_STATUSES: &[&str] = &[
    "superseded",
    "retired",
    "archived",
    "deprecated",
    "frozen",
    "cancelled",
    "completed",
];

#[derive(Debug, Deserialize)]
pub struct Request {
    projects: Vec<Row>,
    issues: Vec<Row>,
    policy: Row,
    max_projects: i64,
    depth: Option<i64>,
    #[serde(default)]
    claimed: Claims,
    supply: Option<BTreeMap<String, Supply>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Claims {
    Keys(BTreeSet<String>),
    ByKey(Row),
}

impl Default for Claims {
    fn default() -> Self {
        Self::Keys(BTreeSet::new())
    }
}

impl Claims {
    fn contains(&self, key: &str) -> bool {
        match self {
            Self::Keys(keys) => keys.contains(key),
            Self::ByKey(rows) => rows.contains_key(key),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Supply {
    depth: Option<i64>,
    seeds_max: Option<i64>,
    brief: Option<String>,
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

fn scalar_id(value: &Value) -> Option<String> {
    match value {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        Value::Bool(id) => Some(if *id { "True" } else { "False" }.to_owned()),
        _ => None,
    }
}

/// Extract focus and paced IDs from raw policy lists or normalized JSON.
pub fn policy_ids(policy: &Row) -> (BTreeSet<String>, BTreeSet<String>) {
    fn ids(value: Option<&Value>) -> BTreeSet<String> {
        match value {
            Some(Value::Object(rows)) => rows.keys().cloned().collect(),
            Some(Value::Array(rows)) => rows
                .iter()
                .filter_map(|row| match row {
                    Value::Object(row) => row.get("project_id").and_then(scalar_id),
                    _ => scalar_id(row),
                })
                .filter(|id| !id.is_empty() && id != "None")
                .collect(),
            _ => BTreeSet::new(),
        }
    }

    if policy.get("enabled").is_some_and(|value| !truthy(value)) {
        return (BTreeSet::new(), BTreeSet::new());
    }
    (ids(policy.get("focus")), ids(policy.get("paced")))
}

/// Human-owned or member-assigned queued issues do not count toward supply.
pub fn is_ai_owned(issue: &Row) -> bool {
    issue.get("assignee_type").and_then(Value::as_str) != Some("member")
        && issue
            .get("metadata")
            .and_then(|metadata| metadata.get("work_owner"))
            .and_then(Value::as_str)
            != Some("human")
}

fn project_id(row: &Row) -> String {
    row.get("project_id")
        .filter(|value| truthy(value))
        .and_then(scalar_id)
        .unwrap_or_default()
}

fn priority_rank(project: &Row) -> u8 {
    match project
        .get("priority")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "urgent" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

/// Select projects using prefiltered queued rows and precomputed local counts.
/// The selected rows retain the caller's project fields plus the selection fields.
pub fn select_starved(request: Request) -> Result<Value, OpsError> {
    let mut queued_by_project = BTreeMap::<_, i64>::new();
    for issue in request.issues.iter().filter(|row| is_ai_owned(row)) {
        *queued_by_project.entry(project_id(issue)).or_default() += 1;
    }
    let (focus, paced) = policy_ids(&request.policy);
    let supply = request.supply.unwrap_or_default();
    let depth = request.depth.unwrap_or(DEFAULT_DEPTH);
    let mut starved = Vec::new();
    let mut skipped = Vec::new();
    let overflow = || OpsError::failed("seed planner count exceeded the integer range");

    for mut project in request.projects {
        let key = project
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| OpsError::invalid_request("projects require string keys"))?
            .to_owned();
        let pid = project_id(&project);
        let local = match project.get("pending_local") {
            None | Some(Value::Null) => 0,
            Some(value) => value.as_i64().ok_or_else(|| {
                OpsError::invalid_request("pending_local must be an integer or null")
            })?,
        };
        let queued = queued_by_project
            .get(&pid)
            .copied()
            .unwrap_or_default()
            .checked_add(local)
            .ok_or_else(overflow)?;
        let rule = supply.get(&key);
        let need = rule
            .and_then(|rule| rule.depth)
            .unwrap_or(depth)
            .checked_sub(queued)
            .ok_or_else(overflow)?;

        let context = project.get("context_status").and_then(Value::as_str);
        let reason = if pid.is_empty() {
            "no_multica_project_id"
        } else if !project.get("import_enabled").is_some_and(truthy) {
            "import_disabled"
        } else if project.get("workspace_exists").is_some_and(|v| !truthy(v)) {
            "workspace_missing"
        } else if project.get("status").and_then(Value::as_str) == Some("cancelled") {
            "cancelled"
        } else if let Some(status) = context.filter(|status| RETIRED_STATUSES.contains(status)) {
            skipped.push(json!({"key": key, "reason": format!("context_{status}")}));
            continue;
        } else if paced.contains(&pid) {
            "paced"
        } else if need <= 0 {
            "stocked"
        } else if request.claimed.contains(&key) {
            "claimed_by_recent_run"
        } else {
            let focused = focus.contains(&pid);
            let seeds = need.min(
                rule.and_then(|rule| rule.seeds_max)
                    .unwrap_or(SEEDS_PER_PROJECT_MAX),
            );
            let sort_key = (!focused, Reverse(seeds), priority_rank(&project), key);
            project.insert("focus".into(), json!(focused));
            project.insert("queued".into(), json!(queued));
            project.insert("seeds".into(), json!(seeds));
            project.insert(
                "brief".into(),
                json!(rule.and_then(|rule| rule.brief.as_deref())),
            );
            starved.push((sort_key, project));
            continue;
        };
        skipped.push(json!({"key": key, "reason": reason}));
    }

    // Stable sort also retains input order for identical ranking tuples.
    starved.sort_by(|a, b| a.0.cmp(&b.0));
    let starved_total = starved.len();
    // Python slice bounds clamp to the length; negative limits count from the end.
    let limit = usize::try_from(request.max_projects.unsigned_abs()).unwrap_or(usize::MAX);
    let split = if request.max_projects < 0 {
        starved_total.saturating_sub(limit)
    } else {
        starved_total.min(limit)
    };
    let mut chosen = Vec::with_capacity(split);
    let mut deferred = Vec::with_capacity(starved_total - split);
    let mut seeds_total = 0_i64;
    for (index, ((_, Reverse(seeds), _, key), project)) in starved.into_iter().enumerate() {
        if index < split {
            seeds_total = seeds_total.checked_add(seeds).ok_or_else(overflow)?;
            chosen.push(project);
        } else {
            deferred.push(key);
        }
    }
    Ok(json!({
        "starved": chosen,
        "deferred": deferred,
        "skipped": skipped,
        "starved_total": starved_total,
        "seeds_total": seeds_total,
    }))
}

pub fn handle_request(value: Value) -> Result<Value, OpsError> {
    let request = serde_json::from_value(value)
        .map_err(|_| OpsError::invalid_request("invalid seed planner request shape"))?;
    select_starved(request)
}
