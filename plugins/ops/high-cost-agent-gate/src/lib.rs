//! Deterministic admission guard for expensive Multica work agents, ported from
//! `high_cost_agent_gate.py`.
//!
//! The crate is offline: it reads no file, clock, process, network or Multica
//! state. The request carries the already-parsed `policy`, the `issue`, the
//! `runs`, the suggested agent or route hint, `agent_name_by_id` and an optional
//! RFC 3339 `now`. Python's `load_policy` file read stays in the vault wrapper;
//! its validation is the `validate_policy` op.
//!
//! # Type boundary
//!
//! Python reads these values through `str()`, `or` and `dict.get` on whatever
//! the caller passes. This port reproduces that for strings, `null`, booleans
//! (`True`/`False`) and integers, including the falsy cases of `str(x or "")`.
//! Floats and non-empty arrays/objects in a text position, a non-object
//! `issue`, `run`, `route_hint` or `agent_name_by_id`, a non-array `runs` or
//! `alternative_agents`, and a non-string `now` return `invalid_request`
//! instead of Python's `repr` or iteration of them. `schema_version` accepts
//! any value Python's `!= 1` treats as equal (`1`, `1.0`, `true`). The
//! `high_cost_failure_evidence` metadata is decoded with `serde_json`, which
//! rejects Python's `NaN`/`Infinity` extensions. Timestamps are compared as
//! instants through the shared `parse_dt`; a naive timestamp is read as UTC,
//! where Python reads it in the host's local zone, so use an explicit offset.
//! When several agents of a policy are invalid, the first one in the object's
//! iteration order is reported.

use agentmesh_autopilot_heartbeat::parse_dt;
use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_autopilot_failure_classification::{classify_failure_code, run_failure_evidence};
use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Vault-relative policy path. Kept for reference; this crate reads no file.
pub const POLICY_REL_PATH: &str =
    "4_Project/Multica-Agent-Strategy/Registry/high-cost-agent-policy.json";
/// The only accepted policy `schema_version`.
pub const SCHEMA_VERSION: i64 = 1;
/// Run statuses (lowercased) that count as a verified cheaper-lane failure.
pub const TERMINAL_FAILURE_STATUSES: [&str; 2] = ["failed", "error"];

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

fn policy_error(message: impl Into<String>) -> OpsError {
    OpsError::failed(message)
}

/// Python `str.strip()`: Unicode whitespace plus the ASCII separators.
fn strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

/// Python `str(value)` for the scalar types this port reproduces.
fn py_str(value: &Value, what: &str) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(invalid(format!(
            "{what} must be a string, integer or boolean"
        ))),
    }
}

/// Python `str(value or "")`.
fn or_empty(value: Option<&Value>, what: &str) -> Result<String, OpsError> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    match value {
        Value::Null | Value::Bool(false) => Ok(String::new()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) if number.as_i64() == Some(0) || number.as_u64() == Some(0) => {
            Ok(String::new())
        }
        Value::Array(items) if items.is_empty() => Ok(String::new()),
        Value::Object(items) if items.is_empty() => Ok(String::new()),
        other => py_str(other, what),
    }
}

fn schema_version_is_one(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(true)) => true,
        Some(Value::Number(number)) => {
            number.as_i64() == Some(SCHEMA_VERSION)
                || number.as_u64() == Some(1)
                || number.as_f64() == Some(1.0)
        }
        _ => false,
    }
}

/// A list whose every item stringifies to a non-blank name.
fn names(values: &[Value], what: &str) -> Result<Option<Vec<String>>, OpsError> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let text = py_str(value, what)?;
        if strip(&text).is_empty() {
            return Ok(None);
        }
        out.push(text);
    }
    Ok(Some(out))
}

/// `validate_policy`: fail closed with the Python messages.
pub fn validate_policy(payload: &Value) -> Result<&Map<String, Value>, OpsError> {
    let payload = payload
        .as_object()
        .ok_or_else(|| policy_error("high-cost policy must be a JSON object"))?;
    if !schema_version_is_one(payload.get("schema_version")) {
        return Err(policy_error("high-cost policy schema_version mismatch"));
    }
    let agents = payload
        .get("agents")
        .and_then(Value::as_object)
        .filter(|agents| !agents.is_empty())
        .ok_or_else(|| policy_error("high-cost policy agents must be a non-empty object"))?;
    for (agent, entry) in agents {
        let Some(entry) = entry.as_object().filter(|_| !strip(agent).is_empty()) else {
            return Err(policy_error(
                "high-cost policy contains an invalid agent entry",
            ));
        };
        let mut modes = Vec::new();
        for key in ["fallback_agents", "allowed_admission_modes"] {
            let values = entry
                .get(key)
                .and_then(Value::as_array)
                .filter(|values| !values.is_empty());
            let listed = match values {
                Some(values) => names(values, &format!("policy {agent}.{key}"))?,
                None => None,
            };
            let Some(listed) = listed else {
                return Err(policy_error(format!(
                    "high-cost policy {agent}.{key} must be a non-empty list"
                )));
            };
            if key == "allowed_admission_modes" {
                modes = listed;
            }
        }
        let required = match entry
            .get("required_failed_agents")
            .and_then(Value::as_array)
        {
            Some(values) => names(values, &format!("policy {agent}.required_failed_agents"))?
                .map(|listed| (values.is_empty(), listed)),
            None => None,
        };
        let Some((required_empty, _)) = required else {
            return Err(policy_error(format!(
                "high-cost policy {agent}.required_failed_agents must be a list of non-empty names"
            )));
        };
        if modes.iter().any(|mode| mode == "after_cheaper_failures") && required_empty {
            return Err(policy_error(format!(
                "high-cost policy {agent}.required_failed_agents is required for after_cheaper_failures"
            )));
        }
    }
    Ok(payload)
}

/// `_json_object`: an object, or the object a string decodes to, else `{}`.
fn json_object(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map.clone(),
        Value::String(text) if !strip(text).is_empty() => {
            match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(map)) => map,
                _ => Map::new(),
            }
        }
        _ => Map::new(),
    }
}

fn issue_scope(issue: &Map<String, Value>) -> Result<Vec<String>, OpsError> {
    let mut scope = Vec::new();
    for key in ["identifier", "id"] {
        let value = or_empty(issue.get(key), &format!("issue.{key}"))?;
        let value = strip(&value);
        if !value.is_empty() {
            scope.push(value.to_owned());
        }
    }
    Ok(scope)
}

fn meta_text(issue: &Map<String, Value>, key: &str) -> Result<String, OpsError> {
    or_empty(
        Some(&metadata(issue, key, json!(""))),
        &format!("issue metadata {key}"),
    )
}

/// `_explicit_override`: `(admitted, reason)`.
fn explicit_override(
    issue: &Map<String, Value>,
    now: Option<&str>,
) -> Result<(bool, &'static str), OpsError> {
    if metadata(issue, "high_cost_admission_approved", Value::Null) != Value::Bool(true) {
        return Ok((false, "explicit_override_not_approved"));
    }
    if meta_text(issue, "high_cost_admission_mode")? != "explicit_override" {
        return Ok((false, "explicit_override_mode_missing"));
    }
    if strip(&meta_text(issue, "high_cost_admission_reason")?).is_empty() {
        return Ok((false, "explicit_override_reason_missing"));
    }
    let approved_scope = meta_text(issue, "high_cost_admission_scope")?;
    if !issue_scope(issue)?
        .iter()
        .any(|scope| scope == strip(&approved_scope))
    {
        return Ok((false, "explicit_override_scope_mismatch"));
    }
    let expires_at = meta_text(issue, "high_cost_admission_expires_at")?;
    if let (Some(expires_at), Some(now)) = (parse_dt(Some(&expires_at)), parse_dt(now)) {
        if expires_at <= now {
            return Ok((false, "explicit_override_expired"));
        }
    }
    Ok((true, "explicit_issue_scoped_override"))
}

/// `_run_agent_id`.
fn run_agent_id(run: &Map<String, Value>) -> Result<String, OpsError> {
    let direct = or_empty(run.get("agent_id"), "run.agent_id")?;
    if !strip(&direct).is_empty() {
        return Ok(strip(&direct).to_owned());
    }
    let Some(agent) = run.get("agent").and_then(Value::as_object) else {
        return Ok(String::new());
    };
    let id = or_empty(agent.get("id"), "run.agent.id")?;
    let id = if id.is_empty() {
        or_empty(agent.get("agent_id"), "run.agent.agent_id")?
    } else {
        id
    };
    Ok(strip(&id).to_owned())
}

/// `_run_failure_code`.
fn run_failure_code(run: &Map<String, Value>) -> Result<String, OpsError> {
    let result = run.get("result").and_then(Value::as_object);
    for source in [Some(run), result].into_iter().flatten() {
        for key in ["failure_code", "error_code"] {
            let value = or_empty(source.get(key), key)?;
            if !strip(&value).is_empty() {
                return Ok(strip(&value).to_owned());
            }
        }
    }
    let (evidence_text, _error, _stderr) = run_failure_evidence(Some(run))?;
    Ok(classify_failure_code(&evidence_text, None, None)?.to_owned())
}

/// `_cheaper_failure_evidence`: `(admitted, reason)`.
fn cheaper_failure_evidence(
    issue: &Map<String, Value>,
    runs: &[&Map<String, Value>],
    required_agents: &[String],
    agent_name_by_id: &Map<String, Value>,
) -> Result<(bool, String), OpsError> {
    if meta_text(issue, "high_cost_admission_mode")? != "after_cheaper_failures" {
        return Ok((false, "cheaper_failure_mode_missing".to_owned()));
    }
    let evidence = json_object(&metadata(issue, "high_cost_failure_evidence", Value::Null));
    if evidence.is_empty() {
        return Ok((false, "cheaper_failure_evidence_missing".to_owned()));
    }
    let mut failed_runs: std::collections::HashMap<String, &Map<String, Value>> =
        std::collections::HashMap::new();
    for run in runs {
        let status = or_empty(run.get("status"), "run.status")?.to_lowercase();
        let id = or_empty(run.get("id"), "run.id")?;
        if TERMINAL_FAILURE_STATUSES.contains(&status.as_str()) && !id.is_empty() {
            failed_runs.insert(id, run);
        }
    }
    let mut used_run_ids: Vec<String> = Vec::new();
    let mut used_agent_ids: Vec<String> = Vec::new();
    for agent in required_agents {
        let Some(record) = evidence.get(agent).and_then(Value::as_object) else {
            return Ok((false, format!("cheaper_failure_missing:{agent}")));
        };
        let field = |key: &str| -> Result<String, OpsError> {
            Ok(strip(&or_empty(record.get(key), key)?).to_owned())
        };
        let (run_id, agent_id, failure_code) =
            (field("run_id")?, field("agent_id")?, field("failure_code")?);
        if run_id.is_empty() || agent_id.is_empty() || failure_code.is_empty() {
            return Ok((false, format!("cheaper_failure_incomplete:{agent}")));
        }
        if used_run_ids.contains(&run_id) {
            return Ok((false, format!("cheaper_failure_run_reused:{agent}")));
        }
        if used_agent_ids.contains(&agent_id) {
            return Ok((false, format!("cheaper_failure_agent_reused:{agent}")));
        }
        let Some(run) = failed_runs.get(&run_id) else {
            return Ok((false, format!("cheaper_failure_run_unverified:{agent}")));
        };
        if run_agent_id(run)? != agent_id {
            return Ok((false, format!("cheaper_failure_run_agent_mismatch:{agent}")));
        }
        let known = or_empty(agent_name_by_id.get(&agent_id), "agent_name_by_id value")?;
        if strip(&known) != agent {
            return Ok((
                false,
                format!("cheaper_failure_agent_identity_unverified:{agent}"),
            ));
        }
        if run_failure_code(run)? != failure_code {
            return Ok((false, format!("cheaper_failure_code_mismatch:{agent}")));
        }
        used_run_ids.push(run_id);
        used_agent_ids.push(agent_id);
    }
    Ok((true, "both_cheaper_lanes_failed".to_owned()))
}

fn string_list(value: Option<&Value>, what: &str) -> Result<Vec<String>, OpsError> {
    let mut out = Vec::new();
    for item in value.and_then(Value::as_array).into_iter().flatten() {
        let text = py_str(item, what)?;
        if !text.is_empty() {
            out.push(text);
        }
    }
    Ok(out)
}

/// `evaluate_high_cost_admission`.
pub fn evaluate_high_cost_admission(
    issue: &Map<String, Value>,
    suggested_agent: Option<&Value>,
    runs: &[&Map<String, Value>],
    policy: &Value,
    agent_name_by_id: &Map<String, Value>,
    now: Option<&str>,
) -> Result<Value, OpsError> {
    let policy = validate_policy(policy)?;
    let agent = or_empty(suggested_agent, "suggested_agent")?;
    let agent = strip(&agent);
    let entry = policy
        .get("agents")
        .and_then(Value::as_object)
        .and_then(|agents| agents.get(agent))
        .and_then(Value::as_object);
    let Some(entry) = entry else {
        let agent = if agent.is_empty() {
            Value::Null
        } else {
            json!(agent)
        };
        return Ok(json!({
            "applicable": false,
            "admitted": true,
            "requested_agent": agent,
            "suggested_agent": agent,
            "reason": "not_high_cost_agent",
        }));
    };

    let fallback_agents = string_list(entry.get("fallback_agents"), "fallback_agents")?;
    let required_agents = string_list(
        entry.get("required_failed_agents"),
        "required_failed_agents",
    )?;
    let allowed_modes = string_list(
        entry.get("allowed_admission_modes"),
        "allowed_admission_modes",
    )?;
    let mode = meta_text(issue, "high_cost_admission_mode")?;
    let mut admitted = false;
    let mut reason = "high_cost_admission_missing".to_owned();
    if !mode.is_empty() && !allowed_modes.contains(&mode) {
        reason = "high_cost_admission_mode_not_allowed".to_owned();
    } else if mode == "explicit_override" {
        let (ok, why) = explicit_override(issue, now)?;
        admitted = ok;
        reason = why.to_owned();
    } else if mode == "after_cheaper_failures" {
        let (ok, why) = cheaper_failure_evidence(issue, runs, &required_agents, agent_name_by_id)?;
        admitted = ok;
        reason = why;
    }
    let suggested = if admitted {
        json!(agent)
    } else {
        fallback_agents
            .first()
            .map_or(Value::Null, |first| json!(first))
    };
    Ok(json!({
        "applicable": true,
        "admitted": admitted,
        "requested_agent": agent,
        "suggested_agent": suggested,
        "fallback_agents": fallback_agents,
        "required_failed_agents": required_agents,
        "admission_mode": if mode.is_empty() { Value::Null } else { json!(mode) },
        "reason": reason,
    }))
}

/// `guard_route_hint`.
pub fn guard_route_hint(
    issue: &Map<String, Value>,
    runs: &[&Map<String, Value>],
    route_hint: &Map<String, Value>,
    policy: &Value,
    agent_name_by_id: &Map<String, Value>,
    now: Option<&str>,
) -> Result<Value, OpsError> {
    let agents = validate_policy(policy)?
        .get("agents")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut guarded = route_hint.clone();
    let alternatives =
        match guarded.get("alternative_agents") {
            None => Vec::new(),
            Some(
                value @ (Value::Null | Value::Bool(false) | Value::String(_) | Value::Number(_)),
            ) if or_empty(Some(value), "alternative_agents")?.is_empty() => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(_) => return Err(invalid("alternative_agents must be an array")),
        };
    let mut surviving = Vec::new();
    for item in &alternatives {
        let name = py_str(item, "alternative_agents item")?;
        if !agents.contains_key(&name) {
            surviving.push(name);
        }
    }
    guarded.insert("alternative_agents".to_owned(), json!(surviving));

    let suggested = or_empty(guarded.get("suggested_agent"), "suggested_agent")?;
    let suggested = (!suggested.is_empty()).then(|| json!(suggested));
    let evaluation = evaluate_high_cost_admission(
        issue,
        suggested.as_ref(),
        runs,
        policy,
        agent_name_by_id,
        now,
    )?;
    guarded.insert("high_cost_admission".to_owned(), evaluation.clone());
    if evaluation["applicable"] != Value::Bool(true) || evaluation["admitted"] == Value::Bool(true)
    {
        return Ok(Value::Object(guarded));
    }

    let chosen = evaluation["suggested_agent"].clone();
    let mut ordered: Vec<String> = Vec::new();
    for name in string_list(evaluation.get("fallback_agents"), "fallback_agents")?
        .into_iter()
        .chain(surviving)
    {
        if !name.is_empty() && !ordered.contains(&name) {
            ordered.push(name);
        }
    }
    ordered.retain(|name| chosen.as_str() != Some(name.as_str()));
    guarded.insert("suggested_agent".to_owned(), chosen);
    guarded.insert("alternative_agents".to_owned(), json!(ordered));
    guarded.insert(
        "route_reason".to_owned(),
        json!(format!(
            "high_cost_gate:{}",
            evaluation["reason"].as_str().unwrap_or_default()
        )),
    );
    guarded.insert("high_cost_admission_blocked".to_owned(), Value::Bool(true));
    Ok(Value::Object(guarded))
}

fn object_field<'a>(
    request: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    request
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(format!("{key} must be an object")))
}

fn runs_field(request: &Map<String, Value>) -> Result<Vec<&Map<String, Value>>, OpsError> {
    request
        .get("runs")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("runs must be an array"))?
        .iter()
        .map(|run| {
            run.as_object()
                .ok_or_else(|| invalid("runs items must be objects"))
        })
        .collect()
}

fn names_field(request: &Map<String, Value>) -> Result<Map<String, Value>, OpsError> {
    match request.get("agent_name_by_id") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(names)) => Ok(names.clone()),
        Some(_) => Err(invalid("agent_name_by_id must be an object or null")),
    }
}

fn now_field(request: &Map<String, Value>) -> Result<Option<&str>, OpsError> {
    match request.get("now") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(now)) => Ok(Some(now)),
        Some(_) => Err(invalid("now must be an RFC 3339 string or null")),
    }
}

/// Stdio entry point: dispatch on `op`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(invalid("request must be a JSON object"));
    };
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("op must be a string"))?;
    let policy = || {
        request
            .get("policy")
            .ok_or_else(|| invalid("policy is required"))
    };
    match op {
        "validate_policy" => {
            validate_policy(policy()?)?;
            Ok(policy()?.clone())
        }
        "evaluate_high_cost_admission" => evaluate_high_cost_admission(
            object_field(&request, "issue")?,
            request.get("suggested_agent"),
            &runs_field(&request)?,
            policy()?,
            &names_field(&request)?,
            now_field(&request)?,
        ),
        "guard_route_hint" => guard_route_hint(
            object_field(&request, "issue")?,
            &runs_field(&request)?,
            object_field(&request, "route_hint")?,
            policy()?,
            &names_field(&request)?,
            now_field(&request)?,
        ),
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}
