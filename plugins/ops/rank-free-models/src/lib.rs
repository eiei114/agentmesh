//! Deterministic ranking core of the vault's `rank-free-models.py`.
//!
//! This crate ports `score`, `evaluate`, `task_models` and `render_summary`.
//! It never fetches the catalog, discovers OpenCode models, reads Multica
//! history or the health file, calls `assignment()`/`apply_plan()`/
//! `lifecycle_plan()` and never writes state or `--apply` results: the caller
//! supplies every collected value as JSON. Python stays the authority, so the
//! ranked order itself (`rows.sort(key=lambda r: (not passing(r), *ranking_key(r)))`)
//! stays with the wrapper.

use std::collections::BTreeSet;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// Benchmark quality used when a model has no matched external evidence.
pub const PRIOR: f64 = 0.25;

/// Metric weights in the order the summary table renders them.
pub const WEIGHTS: [(&str, f64); 9] = [
    ("epoch_mirrorcode", 0.20),
    ("epoch_swe_verified", 0.15),
    ("aider_polyglot", 0.10),
    ("arena_agent", 0.25),
    ("arena_webdev", 0.20),
    ("epoch_gpqa", 0.05),
    ("vendor_deepswe", 0.03),
    ("vendor_swe_verified", 0.01),
    ("hf_lightning_swe", 0.01),
];

/// Vendor-reported metrics: rendered as a raw `/100`, never as a percentile.
pub const VENDOR_METRICS: [&str; 3] = ["vendor_deepswe", "vendor_swe_verified", "hf_lightning_swe"];

/// Benchmark sources in the order Python's `collect_sources` inserts them.
const SOURCE_ORDER: [&str; 6] = [
    "epoch",
    "aider",
    "arena_agent",
    "arena_webdev",
    "llm_stats",
    "hf_lightning",
];

/// The gates `evaluate` writes, in its insertion order.
const EVALUATED_GATES: [&str; 5] = [
    "free",
    "available",
    "not_deprecated",
    "tool_metadata",
    "not_exhausted",
];

/// The gates a pre-v2 weekly snapshot carries.
const LEGACY_GATES: [&str; 5] = ["free", "available", "not_deprecated", "smoke", "tools"];

const RANKING_METHOD: &str = "external-benchmarks-v2";
const AVAILABILITY_EVIDENCE: &str = "catalog+opencode-models; inference not probed";
const EXTERNAL_V1: &str = "external-benchmarks-v1";
const EXTERNAL_V2: &str = "external-benchmarks-v2";

/// `score(row)`: the diagnostic /100 composite, rounded to three decimals.
///
/// External evidence is 70 points, real non-infra success 20 (a neutral `.5`
/// when the model has no real runs), context 6 (cap 200K) and max output 4
/// (cap 32K). A model without a benchmark quality uses [`PRIOR`].
pub fn score(row: &Value) -> Result<f64, OpsError> {
    let real = object_field(row, "real_runs")?;
    let completed = number_field(real, "completed")?.unwrap_or(0.0);
    let failed = number_field(real, "failed_non_infra")?.unwrap_or(0.0);
    let runs = completed + failed;
    let real_rate = if runs == 0.0 { 0.5 } else { completed / runs };
    let metadata = row
        .get("metadata")
        .filter(|value| value.is_object())
        .ok_or_else(|| OpsError::invalid_request("metadata must be an object"))?;
    let limit = object_field(metadata, "limit")?;
    let context = (number_field(limit, "context")?.unwrap_or(0.0).max(0.0) / 200_000.0).min(1.0);
    let output = (number_field(limit, "output")?.unwrap_or(0.0).max(0.0) / 32_000.0).min(1.0);
    let quality = match row.get("benchmark") {
        None => PRIOR,
        Some(benchmark) if benchmark.is_object() => match benchmark.get("quality") {
            None => PRIOR,
            Some(quality) => number(quality, "benchmark.quality")?,
        },
        Some(_) => return Err(OpsError::invalid_request("benchmark must be an object")),
    };
    // Python evaluates `a + b + c + d` left to right; keep that order.
    let composite = 70.0 * quality + 20.0 * real_rate + 6.0 * context + 4.0 * output;
    Ok(round_three(composite))
}

/// Python `round(value, 3)`: the exact binary value, ties to even.
fn round_three(value: f64) -> f64 {
    format!("{value:.3}").parse().unwrap_or(value)
}

/// `evaluate(model, meta, available, zero_cost, exhausted)`.
///
/// The zero-cost classification of the catalog entry is an input flag, so the
/// slice does not import `free_model_slot.zero_cost`.
pub fn evaluate(
    model: &str,
    meta: &Value,
    available: &[Value],
    zero_cost: bool,
    exhausted: &[Value],
) -> Result<Value, OpsError> {
    let metadata = meta
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("meta must be an object"))?;
    let gates = json!({
        "free": zero_cost,
        "available": contains(available, model, "available")?,
        "not_deprecated": !matches!(
            metadata.get("status").and_then(Value::as_str),
            Some("deprecated" | "retired" | "disabled")
        ),
        "tool_metadata": metadata.get("tool_call") == Some(&Value::Bool(true)),
        "not_exhausted": !contains(exhausted, model, "exhausted")?,
    });
    Ok(json!({
        "model": model,
        "metadata": meta,
        "gates": gates,
        "ranking_method": RANKING_METHOD,
        "availability_evidence": AVAILABILITY_EVIDENCE,
    }))
}

fn contains(names: &[Value], model: &str, field: &str) -> Result<bool, OpsError> {
    let mut found = false;
    for name in names {
        let name = name
            .as_str()
            .ok_or_else(|| OpsError::invalid_request(format!("{field} must hold strings")))?;
        found |= name == model;
    }
    Ok(found)
}

/// `task_models(task)`: the `provider/model` names a task row reports.
///
/// The Python set comes back sorted, because a set has no JSON form.
pub fn task_models(task: &Value) -> Result<Vec<String>, OpsError> {
    let task = task
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("task must be an object"))?;
    let mut models = BTreeSet::new();
    for item in usage_items(task)? {
        let item = item
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("usage must hold objects"))?;
        let Some(model) = item.get("model") else {
            continue;
        };
        if !truthy(Some(model)) {
            continue;
        }
        let model = model
            .as_str()
            .ok_or_else(|| OpsError::invalid_request("usage model must be a string"))?;
        let name = if model.contains('/') {
            model.to_owned()
        } else {
            let provider = match item.get("provider") {
                Some(provider) => python_scalar(provider, "usage provider")?,
                None => "opencode".to_owned(),
            };
            format!("{provider}/{model}")
        };
        models.insert(name);
    }
    for key in ["model", "model_id"] {
        let Some(value) = task.get(key) else {
            continue;
        };
        if !truthy(Some(value)) {
            continue;
        }
        let value = value
            .as_str()
            .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))?;
        models.insert(value.to_owned());
    }
    Ok(models.into_iter().collect())
}

/// Python `task.get("usage") or []`: a falsy value reads as no usage.
fn usage_items(task: &Map<String, Value>) -> Result<&[Value], OpsError> {
    match task.get("usage") {
        None => Ok(&[]),
        Some(usage) => match usage.as_array() {
            Some(items) => Ok(items),
            None if !truthy(Some(usage)) => Ok(&[]),
            None => Err(OpsError::invalid_request("usage must be an array")),
        },
    }
}

/// `passing(row)`: every required gate is true (Python `1` equals `True`).
///
/// This mirrors the Python `free_model_slot.passing` that `render_summary`
/// calls; `tests/parity.rs` proves the two copies agree.
pub fn passing(row: &Value) -> bool {
    let external = matches!(
        row.get("ranking_method").and_then(Value::as_str),
        Some(EXTERNAL_V1 | EXTERNAL_V2)
    );
    let required: &[&str] = if external {
        &EVALUATED_GATES
    } else {
        &LEGACY_GATES
    };
    let gates_match = row.get("gates").is_some_and(|gates| {
        gates.as_object().is_some_and(|gates| {
            gates.len() == required.len()
                && required.iter().all(|gate| {
                    gates.get(*gate).is_some_and(|value| {
                        value.as_bool() == Some(true) || value.as_f64() == Some(1.0)
                    })
                })
        })
    });
    gates_match
        && (external
            || row
                .get("evals")
                .and_then(Value::as_array)
                .is_some_and(|evals| {
                    evals.len() >= 2 && evals.iter().all(|eval| truthy(eval.get("passed")))
                }))
}

/// `render_summary(data)`: the weekly Markdown table after the JSON snapshot.
pub fn render_summary(data: &Value) -> Result<String, OpsError> {
    if !data.is_object() {
        return Err(OpsError::invalid_request("data must be an object"));
    }
    let mut lines = vec![
        format!("# Free model ranking {}", text_field(data, "date")?),
        String::new(),
        text_field(data, "benchmark_mode")?,
        String::new(),
        text_field(data, "coverage_note")?,
        String::new(),
        "No model inference calls. Assignment preview only unless --apply.".to_owned(),
        String::new(),
        "Independent: raw / percentile (0..100). Vendor-reported: raw /100, not percentile. Missing cells include match status.".to_owned(),
        String::new(),
        "Order: external evidence, real completed runs, context, ID. Composite /100 is diagnostic only.".to_owned(),
        String::new(),
        format!(
            "| Rank | Model | Composite | External /100 | Match | {} | Real completed / failed / infra |",
            metric_names().join(" | ")
        ),
        format!("|---|---|---:|---:|---|{}", "---|".repeat(WEIGHTS.len() + 1)),
    ];
    let mut rank = 0_u64;
    let models = data
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("models must be an array"))?;
    for row in models {
        let gates = map_required(row, "gates")?;
        if !truthy(gates.get("available")) {
            continue;
        }
        let passes = passing(row);
        if passes {
            rank += 1;
        }
        let benchmark = object_required(row, "benchmark")?;
        let sources = object_required(benchmark, "sources")?;
        let quality = number(
            benchmark
                .get("quality")
                .ok_or_else(|| OpsError::invalid_request("benchmark.quality is missing"))?,
            "benchmark.quality",
        )?;
        let mut cells = Vec::with_capacity(WEIGHTS.len());
        for (metric, _) in WEIGHTS {
            let cell = sources
                .get(metric)
                .filter(|value| value.is_object())
                .ok_or_else(|| OpsError::invalid_request(format!("sources.{metric} is missing")))?;
            cells.push(metric_cell(metric, cell)?);
        }
        let real = object_required(row, "real_runs")?;
        lines.push(format!(
            "| {} | {} | {} | {:.3} | {} | {} | {} / {} / {} |",
            if passes {
                rank.to_string()
            } else {
                failing_gates(gates)
            },
            text_field(row, "model")?,
            python_float(number(
                row.get("score")
                    .ok_or_else(|| OpsError::invalid_request("score is missing"))?,
                "score",
            )?),
            100.0 * quality,
            text_field(benchmark, "status")?,
            cells.join(" | "),
            python_count(real.get("completed"))?,
            python_count(real.get("failed_non_infra"))?,
            python_count(real.get("infra"))?,
        ));
    }
    lines.push(String::new());
    lines.push("## Sources".to_owned());
    lines.push(String::new());
    let benchmark_sources = map_required(data, "benchmark_sources")?;
    for name in ordered_keys(benchmark_sources, &SOURCE_ORDER) {
        let source = &benchmark_sources[name];
        lines.push(format!(
            "- {}; status={}, stale={}, fetched_at={}, age_seconds={}; {}",
            text_field(source, "credit")?,
            text_field(source, "status")?,
            text_field(source, "stale")?,
            text_field(source, "fetched_at")?,
            text_field(source, "age_seconds")?,
            source_reason(source)?,
        ));
    }
    lines.push(String::new());
    lines.push(
        "Benchmark observation dates and exact entry IDs are in JSON; fetch age does not imply fresh evaluations."
            .to_owned(),
    );
    lines.push(String::new());
    let signal_errors = data
        .get("signal_errors")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("signal_errors must be an array"))?;
    lines.push(format!("Signal read errors: {}", signal_errors.len()));
    lines.push(String::new());
    lines.push("## Assignment dry-run".to_owned());
    lines.push(String::new());
    lines.push("| Agent | Tier | Target |".to_owned());
    lines.push("|---|---|---|".to_owned());
    let assignment_plan = data
        .get("assignment_plan")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("assignment_plan must be an array"))?;
    for entry in assignment_plan {
        let target = object_required(entry, "target")?;
        lines.push(format!(
            "| {} | {} | {} |",
            text_field(entry, "name")?,
            text_field(entry, "tier")?,
            text_field(target, "model")?
        ));
    }
    if let Some(lane_plan) = data.get("lane_plan") {
        render_lane_plan(&mut lines, lane_plan)?;
    }
    Ok(lines.join("\n") + "\n")
}

fn render_lane_plan(lines: &mut Vec<String>, lane_plan: &Value) -> Result<(), OpsError> {
    let policy = object_required(lane_plan, "policy")?;
    lines.push(String::new());
    lines.push("## Fixed-model implementation lane plan".to_owned());
    lines.push(String::new());
    lines.push(
        "Template retained, excluded from slot/dispatch. Copies retain skills and permissions."
            .to_owned(),
    );
    lines.push(format!(
        "Per-lane cap 2; global free cap {}.",
        text_field(policy, "global_free_cap")?
    ));
    lines.push(String::new());
    let actions = lane_plan
        .get("actions")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("lane_plan.actions must be an array"))?;
    for action in actions {
        let kind = text_field(action, "action")?;
        if kind == "reassign" {
            let issue = object_required(action, "issue")?;
            let identifier = match issue.get("identifier") {
                Some(identifier) if truthy(Some(identifier)) => {
                    python_scalar(identifier, "issue identifier")?
                }
                _ => text_field(issue, "id")?,
            };
            let target = match action.get("to_id") {
                Some(to_id) if truthy(Some(to_id)) => python_scalar(to_id, "to_id")?,
                _ => "ID after copy".to_owned(),
            };
            lines.push(format!(
                "- reassign {identifier}: {} -> {} ({target}), --no-start",
                text_field(action, "from_id")?,
                text_field(action, "to_name")?
            ));
        } else {
            let lane = object_required(action, "lane")?;
            let id = match lane.get("id") {
                Some(id) if truthy(Some(id)) => python_scalar(id, "lane id")?,
                _ => "ID after copy".to_owned(),
            };
            let rank = match lane.get("rank") {
                Some(rank) => python_scalar(rank, "lane rank")?,
                None => "None".to_owned(),
            };
            lines.push(format!(
                "- {kind} {}: {}, id={id}, rank={rank}",
                text_field(lane, "name")?,
                text_field(lane, "model")?
            ));
        }
    }
    let deferred = lane_plan
        .get("deferred")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("lane_plan.deferred must be an array"))?;
    for row in deferred {
        lines.push(format!("- defer {}", python_dumps(row)));
    }
    if actions.is_empty() {
        lines.push("- No lane changes.".to_owned());
    }
    Ok(())
}

/// One metric cell: `raw / percentile`, a vendor raw score, or `— (status)`.
fn metric_cell(metric: &str, source: &Value) -> Result<String, OpsError> {
    let status = source
        .get("status")
        .ok_or_else(|| OpsError::invalid_request(format!("sources.{metric}.status is missing")))?;
    match source.get("raw") {
        None | Some(Value::Null) => Ok(format!("— ({})", python_scalar(status, "status")?)),
        Some(raw) => {
            let raw = number(raw, "raw")?;
            if VENDOR_METRICS.contains(&metric) {
                return Ok(format!("{raw:.3} (vendor-reported)"));
            }
            let percentile = number(
                source
                    .get("percentile")
                    .ok_or_else(|| OpsError::invalid_request("percentile is missing"))?,
                "percentile",
            )?;
            Ok(format!("{raw:.3} / {:.1}", 100.0 * percentile))
        }
    }
}

/// The gates that failed, in `evaluate`'s order, then any remaining key.
fn failing_gates(gates: &Map<String, Value>) -> String {
    let mut names: Vec<&str> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for gate in EVALUATED_GATES {
        if let Some(value) = gates.get(gate) {
            seen.push(gate);
            if !truthy(Some(value)) {
                names.push(gate);
            }
        }
    }
    for (gate, value) in gates {
        if !seen.contains(&gate.as_str()) && !truthy(Some(value)) {
            names.push(gate);
        }
    }
    names.join(", ")
}

fn metric_names() -> Vec<&'static str> {
    WEIGHTS.iter().map(|(name, _)| *name).collect()
}

/// The source's `reason`, else its `error`, else an empty string.
fn source_reason(source: &Value) -> Result<String, OpsError> {
    if let Some(reason) = source.get("reason") {
        return python_scalar(reason, "reason");
    }
    match source.get("error") {
        Some(error) => python_scalar(error, "error"),
        None => Ok(String::new()),
    }
}

/// Canonical order first, then any other key in `serde_json` map order.
fn ordered_keys<'a>(object: &'a Map<String, Value>, order: &[&'static str]) -> Vec<&'a str> {
    let mut names: Vec<&str> = order
        .iter()
        .filter(|name| object.contains_key(**name))
        .copied()
        .collect();
    for name in object.keys() {
        if !order.contains(&name.as_str()) {
            names.push(name);
        }
    }
    names
}

fn object_field<'a>(value: &'a Value, field: &str) -> Result<Option<&'a Value>, OpsError> {
    match value.get(field) {
        Some(value) if !value.is_object() => Err(OpsError::invalid_request(format!(
            "{field} must be an object"
        ))),
        value => Ok(value),
    }
}

fn object_required<'a>(value: &'a Value, field: &str) -> Result<&'a Value, OpsError> {
    value
        .get(field)
        .filter(|value| value.is_object())
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))
}

fn map_required<'a>(value: &'a Value, field: &str) -> Result<&'a Map<String, Value>, OpsError> {
    object_required(value, field)?
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))
}

fn number(value: &Value, field: &str) -> Result<f64, OpsError> {
    value
        .as_f64()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be a number")))
}

fn number_field(object: Option<&Value>, field: &str) -> Result<Option<f64>, OpsError> {
    match object.and_then(|object| object.get(field)) {
        None => Ok(None),
        Some(value) => number(value, field).map(Some),
    }
}

/// Python truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(object)) => !object.is_empty(),
    }
}

/// Python `str(value)` for the scalars a rendered line interpolates.
fn python_scalar(value: &Value, field: &str) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) => Ok(python_number(number)),
        Value::String(text) => Ok(text.clone()),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(format!(
            "{field} must be text or a number"
        ))),
    }
}

fn text_field(value: &Value, field: &str) -> Result<String, OpsError> {
    python_scalar(
        value
            .get(field)
            .ok_or_else(|| OpsError::invalid_request(format!("{field} is missing")))?,
        field,
    )
}

/// Python `str()` of an optional count: a missing key is `0`.
fn python_count(value: Option<&Value>) -> Result<String, OpsError> {
    match value {
        None => Ok("0".to_owned()),
        Some(value) => python_scalar(value, "real_runs count"),
    }
}

/// Python `repr` of a JSON number: shortest round-trip, `.0` on a whole float.
fn python_number(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        value.to_string()
    } else if let Some(value) = number.as_u64() {
        value.to_string()
    } else if let Some(value) = number.as_f64() {
        python_float(value)
    } else {
        number.to_string()
    }
}

fn python_float(value: f64) -> String {
    let text = format!("{value}");
    if text.contains(['.', 'e', 'E', 'n', 'i']) {
        text
    } else {
        format!("{text}.0")
    }
}

/// Python `json.dumps(value, ensure_ascii=False)` for a deferred plan row.
///
/// `serde_json` keeps object keys sorted, so the text matches Python when the
/// Python dict was built in sorted key order (the lane plan's `deferred` rows
/// are: `agent_id`/`issue_id`/`reason`, and `agent_id`/`reason`/`run_ids`).
fn python_dumps(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(python_dumps)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(object) => format!(
            "{{{}}}",
            object
                .iter()
                .map(|(key, value)| format!("{}: {}", json_string(key), python_dumps(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Null => "null".to_owned(),
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(number) => python_number(number),
        Value::String(text) => json_string(text),
    }
}

/// Python `json.dumps` string escaping with `ensure_ascii=False`.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Dispatch one JSON request without consulting any external state.
///
/// The request's `operation` selects the ported function: `score` reads `row`,
/// `evaluate` reads `model`, `meta`, `available`, `zero_cost` and `exhausted`,
/// `task_models` reads `task`, and `render_summary` reads `data`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let field = |name: &str| {
        request
            .get(name)
            .cloned()
            .ok_or_else(|| OpsError::invalid_request(format!("{name} is missing")))
    };
    match request.get("operation").and_then(Value::as_str) {
        Some("score") => Ok(json!(score(&field("row")?)?)),
        Some("evaluate") => {
            let model = request
                .get("model")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("model must be a string"))?;
            let available = request
                .get("available")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("available must be an array"))?;
            let exhausted = request
                .get("exhausted")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("exhausted must be an array"))?;
            let zero_cost = request
                .get("zero_cost")
                .and_then(Value::as_bool)
                .ok_or_else(|| OpsError::invalid_request("zero_cost must be a boolean"))?;
            evaluate(model, &field("meta")?, available, zero_cost, exhausted)
        }
        Some("task_models") => Ok(json!(task_models(&field("task")?)?)),
        Some("render_summary") => Ok(json!(render_summary(&field("data")?)?)),
        _ => Err(OpsError::invalid_request("unknown ranking operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(context: u64, output: u64) -> Value {
        json!({"limit": {"context": context, "output": output}})
    }

    fn row(quality: f64, real: Value, context: u64, output: u64) -> Value {
        json!({
            "benchmark": {"quality": quality},
            "real_runs": real,
            "metadata": limit(context, output),
        })
    }

    fn gates(free: bool, available: bool, deprecated: bool, tool: bool, exhausted: bool) -> Value {
        json!({
            "free": free,
            "available": available,
            "not_deprecated": !deprecated,
            "tool_metadata": tool,
            "not_exhausted": !exhausted,
        })
    }

    fn evaluated(
        model: &str,
        meta: Value,
        available: &[&str],
        zero_cost: bool,
        exhausted: &[&str],
    ) -> Value {
        let available: Vec<Value> = available.iter().map(|name| json!(name)).collect();
        let exhausted: Vec<Value> = exhausted.iter().map(|name| json!(name)).collect();
        evaluate(model, &meta, &available, zero_cost, &exhausted).unwrap()
    }

    #[test]
    fn score_without_real_runs_uses_the_neutral_prior_rate() {
        let row = row(0.75, json!({}), 0, 0);
        assert_eq!(score(&row).unwrap(), 62.5);
    }

    #[test]
    fn score_with_every_run_completed_is_one() {
        let row = row(0.5, json!({"completed": 40, "failed_non_infra": 0}), 0, 0);
        assert_eq!(score(&row).unwrap(), 55.0);
    }

    #[test]
    fn score_counts_only_non_infra_failures() {
        let mixed = row(
            0.5,
            json!({"completed": 3, "failed_non_infra": 2, "infra": 99}),
            0,
            0,
        );
        assert_eq!(score(&mixed).unwrap(), 47.0);
        let no_real_runs = row(0.5, json!({"infra": 99}), 0, 0);
        assert_eq!(score(&mixed).unwrap(), score(&no_real_runs).unwrap() + 2.0);
    }

    #[test]
    fn score_without_a_benchmark_uses_the_prior() {
        let unknown = json!({"real_runs": {}, "metadata": limit(0, 0)});
        assert_eq!(score(&unknown).unwrap(), 27.5);
        let neutral = row(PRIOR, json!({}), 0, 0);
        assert_eq!(score(&neutral).unwrap(), score(&unknown).unwrap());
    }

    #[test]
    fn score_caps_context_and_output_and_clamps_negatives() {
        let capped = row(PRIOR, json!({"completed": 1}), 2_000_000, 320_000);
        assert_eq!(score(&capped).unwrap(), 47.5);
        let clamped = json!({
            "benchmark": {"quality": PRIOR},
            "real_runs": {"completed": 1},
            "metadata": {"limit": {"context": -500, "output": -1}},
        });
        assert_eq!(score(&clamped).unwrap(), 37.5);
    }

    #[test]
    fn score_rounds_like_python_half_to_even() {
        let row = row(
            1.0 / 3.0,
            json!({"completed": 1, "failed_non_infra": 2}),
            1,
            1,
        );
        let composite = 70.0 * (1.0 / 3.0)
            + 20.0 * (1.0 / 3.0)
            + 6.0 * (1.0 / 200_000.0)
            + 4.0 * (1.0 / 32_000.0);
        assert_eq!(score(&row).unwrap(), round_three(composite));
        assert_eq!(score(&row).unwrap(), 30.0);
    }

    #[test]
    fn evaluate_reports_each_gate() {
        let meta = json!({"cost": {"input": 0, "output": 0}, "tool_call": true, "limit": {}});
        assert_eq!(
            evaluated("opencode/a", meta.clone(), &["opencode/a"], true, &[])["gates"],
            gates(true, true, false, true, false)
        );
        assert_eq!(
            evaluated("opencode/a", meta.clone(), &[], true, &[])["gates"],
            gates(true, false, false, true, false)
        );
        let paid = json!({"cost": {"input": 1, "output": 0}, "tool_call": true});
        assert_eq!(
            evaluated("opencode/a", paid, &["opencode/a"], false, &[])["gates"],
            gates(false, true, false, true, false)
        );
        let deprecated = json!({"status": "retired", "tool_call": true});
        assert_eq!(
            evaluated("opencode/a", deprecated, &["opencode/a"], true, &[])["gates"],
            gates(true, true, true, true, false)
        );
        let no_tool_call = json!({"tool_call": "true"});
        assert_eq!(
            evaluated("opencode/a", no_tool_call, &["opencode/a"], true, &[])["gates"],
            gates(true, true, false, false, false)
        );
        assert_eq!(
            evaluated(
                "opencode/a",
                meta.clone(),
                &["opencode/a"],
                true,
                &["opencode/a"]
            )["gates"],
            gates(true, true, false, true, true)
        );
        assert_eq!(
            evaluated("opencode/a", meta, &["opencode/a"], true, &[])["ranking_method"],
            json!("external-benchmarks-v2")
        );
    }

    #[test]
    fn task_models_normalises_the_provider_prefix() {
        let task = json!({"usage": [
            {"model": "vendor/alpha"},
            {"model": "beta", "provider": "acme"},
            {"model": "gamma"},
            {"model": ""},
        ]});
        assert_eq!(
            task_models(&task).unwrap(),
            vec![
                "acme/beta".to_owned(),
                "opencode/gamma".to_owned(),
                "vendor/alpha".to_owned()
            ]
        );
        let fields = json!({"model": "delta", "model_id": "vendor/epsilon",
                            "usage": [{"model": "vendor/epsilon"}]});
        assert_eq!(
            task_models(&fields).unwrap(),
            vec!["delta".to_owned(), "vendor/epsilon".to_owned()]
        );
        assert!(task_models(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn passing_requires_exactly_the_external_gates() {
        let mut external = evaluated(
            "opencode/a",
            json!({"tool_call": true}),
            &["opencode/a"],
            true,
            &[],
        );
        assert!(passing(&external));
        external["gates"]["tool_metadata"] = json!(1);
        assert!(passing(&external));
        external["gates"]["extra"] = json!(true);
        assert!(!passing(&external));
        let legacy = json!({"gates": {
            "free": true, "available": true, "not_deprecated": true, "smoke": true, "tools": true,
        }, "evals": [{"passed": true}, {"passed": 1}]});
        assert!(passing(&legacy));
        assert!(!passing(
            &json!({"gates": legacy["gates"].clone(), "evals": [{"passed": true}]})
        ));
    }

    fn summary_data() -> Value {
        let mut sources = Map::new();
        for (name, credit) in [
            ("epoch", "Epoch synthetic (CC BY 4.0)"),
            ("aider", "Aider synthetic (Apache-2.0)"),
            ("arena_agent", "Arena synthetic (CC BY 4.0)"),
            ("arena_webdev", "Arena synthetic (CC BY 4.0)"),
            ("llm_stats", "LLM Stats synthetic"),
            ("hf_lightning", "NVIDIA synthetic"),
        ] {
            sources.insert(
                name.to_owned(),
                json!({
                    "url": "https://example.invalid/synthetic", "credit": credit, "metrics": {},
                    "stale": false, "fetched_at": "2026-11-30T00:00:00+00:00", "age_seconds": 60,
                    "status": "live",
                }),
            );
        }
        let mut metric_sources = Map::new();
        for (metric, _) in WEIGHTS {
            let mut source = json!({"status": "no_alias", "raw": null, "percentile": null});
            if metric == "epoch_mirrorcode" {
                source = json!({"status": "matched", "raw": 88.5, "percentile": 0.88});
            }
            if metric == "vendor_deepswe" {
                source = json!({"status": "matched", "raw": 72.0, "percentile": null});
            }
            metric_sources.insert(metric.to_owned(), source);
        }
        let row = json!({
            "model": "opencode/synthetic-a", "score": 78.125,
            "metadata": {"limit": {"context": 200_000, "output": 32_000}},
            "gates": gates(true, true, false, true, false),
            "ranking_method": "external-benchmarks-v2",
            "real_runs": {"completed": 4, "failed_non_infra": 1, "infra": 2},
            "benchmark": {"quality": 0.8125, "status": "matched", "sources": metric_sources},
        });
        let excluded = json!({
            "model": "opencode/synthetic-b", "score": 40.0,
            "metadata": {}, "gates": gates(false, true, false, true, true),
            "ranking_method": "external-benchmarks-v2", "real_runs": {},
            "benchmark": {"quality": PRIOR, "status": "alias_missing",
                "sources": row["benchmark"]["sources"].clone()},
        });
        let unavailable = json!({
            "model": "opencode/synthetic-c", "score": 20.0,
            "metadata": {}, "gates": gates(true, false, false, true, false),
            "ranking_method": "external-benchmarks-v2", "real_runs": {},
            "benchmark": {"quality": PRIOR, "status": "matched",
                "sources": row["benchmark"]["sources"].clone()},
        });
        json!({
            "date": "2026-12-01",
            "benchmark_mode": "external benchmarks + real runs + metadata",
            "coverage_note": "Independent coding/agentic matches among eligible models: 1/1.",
            "models": [row, excluded, unavailable],
            "benchmark_sources": sources,
            "signal_errors": [],
            "assignment_plan": [
                {"name": "lane-one", "tier": "core", "target": {"model": "opencode/synthetic-a"}},
            ],
        })
    }

    #[test]
    fn render_summary_renders_metrics_and_gate_reasons() {
        let text = render_summary(&summary_data()).unwrap();
        assert!(
            text.starts_with("# Free model ranking 2026-12-01\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "| 1 | opencode/synthetic-a | 78.125 | 81.250 | matched | 88.500 / 88.0 |"
            ),
            "{text}"
        );
        assert!(text.contains("| — (no_alias) |"), "{text}");
        assert!(text.contains("| 72.000 (vendor-reported) |"), "{text}");
        assert!(
            text.contains("| free, not_exhausted | opencode/synthetic-b |"),
            "{text}"
        );
        assert!(!text.contains("opencode/synthetic-c"), "{text}");
        assert!(text.contains("| 4 / 1 / 2 |"), "{text}");
        assert!(text.contains("Signal read errors: 0"), "{text}");
        assert!(text.ends_with("\n"), "{text}");
    }

    #[test]
    fn render_summary_renders_both_lane_plans() {
        let mut empty = summary_data();
        empty["lane_plan"] = json!({
            "policy": {"global_free_cap": 2}, "actions": [], "deferred": [],
        });
        let text = render_summary(&empty).unwrap();
        assert!(
            text.contains("Per-lane cap 2; global free cap 2.\n"),
            "{text}"
        );
        assert!(text.contains("- No lane changes."), "{text}");

        let mut populated = summary_data();
        populated["lane_plan"] = json!({
            "policy": {"global_free_cap": 3},
            "actions": [
                {"action": "reassign", "issue": {"identifier": "SYN-1", "id": "issue-1"},
                 "from_id": "agent-1", "to_name": "lane-three", "to_id": null},
                {"action": "add", "lane": {"name": "lane-four", "model": "opencode/synthetic-c",
                 "id": null, "rank": 4}},
            ],
            "deferred": [{"agent_id": "agent-9", "reason": "active_runs", "run_ids": ["run-1", "run-2"]}],
        });
        let text = render_summary(&populated).unwrap();
        assert!(
            text.contains("- reassign SYN-1: agent-1 -> lane-three (ID after copy), --no-start"),
            "{text}"
        );
        assert!(
            text.contains("- add lane-four: opencode/synthetic-c, id=ID after copy, rank=4"),
            "{text}"
        );
        assert!(
            text.contains(r#"- defer {"agent_id": "agent-9", "reason": "active_runs", "run_ids": ["run-1", "run-2"]}"#),
            "{text}"
        );
        assert!(!text.contains("- No lane changes."), "{text}");
    }

    #[test]
    fn python_scalars_follow_str_and_json_dumps() {
        assert_eq!(python_scalar(&json!(null), "x").unwrap(), "None");
        assert_eq!(python_scalar(&json!(true), "x").unwrap(), "True");
        assert_eq!(python_scalar(&json!(12.0), "x").unwrap(), "12.0");
        assert_eq!(python_scalar(&json!(-3), "x").unwrap(), "-3");
        assert_eq!(python_float(1e-7), format!("{}", 1e-7));
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(json_string("é"), "\"é\"");
        assert_eq!(
            python_dumps(&json!({"b": 1, "a": ["x", null]})),
            r#"{"a": ["x", null], "b": 1}"#
        );
    }

    #[test]
    fn handle_rejects_unknown_requests() {
        for request in [
            json!({}),
            json!({"operation": "sort"}),
            json!({"operation": "score"}),
            json!({"operation": "score", "row": []}),
            json!({"operation": "evaluate", "model": "m", "meta": {}, "zero_cost": true}),
            json!({"operation": "render_summary", "data": []}),
        ] {
            assert_eq!(
                handle(request).unwrap_err().kind,
                agentmesh_ops_kit::ErrorKind::InvalidRequest
            );
        }
        assert_eq!(
            handle(json!({"operation": "score", "row": row(0.5, json!({}), 0, 0)})).unwrap(),
            json!(45.0)
        );
    }
}
