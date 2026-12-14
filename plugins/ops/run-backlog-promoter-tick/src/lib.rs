//! Deterministic port of the backlog promoter tick's compact step summary.
//!
//! `run_tick` in the vault's `run-backlog-promoter-tick.py` runs eight fixed
//! steps and reduces each step's already-decoded stdout to a few counts, then
//! picks one outcome label: a selector or apply failure, `fast_exit`,
//! `no_candidate`, `review_drain_mode` or `promoted`. This crate ports that
//! reduction and nothing else. It never runs a step, never touches the board,
//! never promotes anything and never reads or writes state.
//!
//! The caller supplies what the controller would otherwise collect: one entry
//! per stage with the step's `exit` code, `stdout` and `stderr` text, plus
//! whether review drain mode was active. Nothing else is read.
//!
//! Stage names are the keys of Python's own `steps` dictionary, so the response
//! is a plain JSON comparison against `run_tick`'s result:
//!
//! | stage | script Python runs |
//! | --- | --- |
//! | `metadata_compact` | `compact-issue-metadata.py --apply --json` |
//! | `contract_normalize` | `normalize-issue-contract.py --apply --json` |
//! | `review_reconcile` | `reconcile-review-queue.py --apply --json` |
//! | `review_coverage` | `audit-review-coverage.py --json` |
//! | `sdk_codemod` | `run-sdk-codemods.py --apply --json` |
//! | `supply_topup` | `seed-dependency-repairs.py --apply --json` (skipped while draining) |
//! | `selector` | `run-backlog-promoter-selector.py [--special-only]` |
//! | `apply` | `apply-backlog-promotions.py --apply --json` |
//!
//! A stage the tick never reaches is never decoded, so a request may omit
//! `supply_topup` in drain mode, or `apply` whenever the selector stops the
//! tick. A stage the tick needs but the request does not carry is an
//! `invalid_request`.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Health label when the selector asked the tick to stop early.
pub const HEALTH_FAST_EXIT: &str = "fast_exit";
/// Health label when the selector ran and offered no promotion candidate.
pub const HEALTH_NO_CANDIDATE: &str = "no_candidate";
/// Health label for a tick that ran while review drain mode was active.
pub const HEALTH_REVIEW_DRAIN_MODE: &str = "review_drain_mode";
/// Health label for a tick that applied promotions.
pub const HEALTH_PROMOTED: &str = "promoted";

/// `reason` of a tick whose selector step failed or printed no selector object.
pub const REASON_SELECTOR_FAILED: &str = "selector_failed";
/// `reason` of a tick whose promotion apply step failed or printed no object.
pub const REASON_APPLY_FAILED: &str = "apply_failed";

/// Characters kept from a failed step's error text: Python's `[-400:]`.
pub const DETAIL_LIMIT: usize = 400;

/// Marker the selector prints after the JSON document the tick reads.
pub const SELECTOR_RESULT_MARKER: &str = "RUN_ONLY_RESULT_JSON:";

/// Stage name and the script Python runs for it, in execution order.
pub const STAGES: [(&str, &str); 8] = [
    ("metadata_compact", "compact-issue-metadata.py"),
    ("contract_normalize", "normalize-issue-contract.py"),
    ("review_reconcile", "reconcile-review-queue.py"),
    ("review_coverage", "audit-review-coverage.py"),
    ("sdk_codemod", "run-sdk-codemods.py"),
    ("supply_topup", "seed-dependency-repairs.py"),
    ("selector", "run-backlog-promoter-selector.py"),
    ("apply", "apply-backlog-promotions.py"),
];

/// The five compact supply/maintenance steps and the keys each one reports.
const COUNT_STEPS: [(&str, [&str; 3]); 5] = [
    ("metadata_compact", ["scanned", "compacted", "errors"]),
    ("contract_normalize", ["scanned", "normalized", "errors"]),
    ("review_reconcile", ["scanned", "actions", "errors"]),
    ("review_coverage", ["gaps", "streak", "errors"]),
    ("sdk_codemod", ["candidates", "done", "errors"]),
];

/// The conditional supply step's keys.
const SUPPLY_TOPUP_KEYS: [&str; 4] = ["decision", "ready_ai", "created", "errors"];

/// One collected step: its exit code and the two captured text streams.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    exit: i64,
    stdout: String,
    stderr: String,
}

/// Build the tick summary `run_tick` returns from precollected step results.
///
/// The request is `{"drain_active": bool, "steps": {<stage>: {"exit": int,
/// "stdout": string, "stderr": string}}}`. An absent or `null` `drain_active`
/// means the drain marker was not active; an absent stage is the empty stage.
/// The result is Python's `run_tick` dictionary, including its `ok`, `health`,
/// `promoted` and per-stage `steps` entries, or its `selector_failed` /
/// `apply_failed` documents with the error detail already bounded.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let drain_active = match request.get("drain_active") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(active)) => *active,
        Some(_) => return Err(OpsError::invalid_request("drain_active must be a boolean")),
    };
    let steps = request
        .get("steps")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("steps must be an object"))?;

    let mut summary = Map::new();
    for (stage, keys) in COUNT_STEPS {
        let step = read_step(steps, stage)?;
        let payload = json_output(&step.stdout);
        summary.insert(stage.to_owned(), counts(&step, payload.as_ref(), &keys));
    }
    // Python runs the supply top-up only outside review drain mode, so a tick
    // in drain mode never reports the stage.
    if !drain_active {
        let step = read_step(steps, "supply_topup")?;
        let payload = json_output(&step.stdout);
        summary.insert(
            "supply_topup".to_owned(),
            counts(&step, payload.as_ref(), &SUPPLY_TOPUP_KEYS),
        );
    }

    let selector_step = read_step(steps, "selector")?;
    // The selector prints its document before `RUN_ONLY_RESULT_JSON:`: the
    // tick reads everything before the first marker and ignores the tail.
    let selector_text = selector_step
        .stdout
        .split(SELECTOR_RESULT_MARKER)
        .next()
        .unwrap_or_default();
    let selector_document = json_output(selector_text);
    let selector = match (&selector_document, selector_step.exit) {
        (Some(Value::Object(document)), 0) => document,
        _ => return Ok(failure(&selector_step, REASON_SELECTOR_FAILED, summary)),
    };

    let candidates = selector.get("promotion_candidates");
    let candidate_count = length_of(candidates, "steps.selector promotion_candidates")?;
    let cap = object_or_empty(selector, "cap_state")?;
    let mut selector_summary = Map::new();
    selector_summary.insert("decision".to_owned(), echo(selector, "decision"));
    selector_summary.insert("reason".to_owned(), echo(selector, "reason"));
    selector_summary.insert("special_only".to_owned(), json!(drain_active));
    selector_summary.insert(
        "promotion_candidate_count".to_owned(),
        json!(candidate_count),
    );
    selector_summary.insert(
        "startable_todo_total".to_owned(),
        cap.map(|cap| echo(cap, "startable_todo_total"))
            .unwrap_or(Value::Null),
    );
    selector_summary.insert(
        "min_startable_todo_target".to_owned(),
        cap.map(|cap| echo(cap, "min_startable_todo_target"))
            .unwrap_or(Value::Null),
    );
    selector_summary.insert(
        "skipped_summary".to_owned(),
        echo(selector, "skipped_summary"),
    );
    summary.insert("selector".to_owned(), Value::Object(selector_summary));

    let fast_exit = truthy(selector.get("fast_exit_required"))
        || selector.get("decision").and_then(Value::as_str) == Some("stop");
    if fast_exit {
        return Ok(json!({
            "ok": true,
            "health": HEALTH_FAST_EXIT,
            "promoted": 0,
            "steps": summary,
        }));
    }
    if !truthy(candidates) {
        let health = if drain_active {
            HEALTH_REVIEW_DRAIN_MODE
        } else {
            HEALTH_NO_CANDIDATE
        };
        return Ok(json!({
            "ok": true,
            "health": health,
            "promoted": 0,
            "steps": summary,
        }));
    }

    let apply_step = read_step(steps, "apply")?;
    let applied_document = json_output(&apply_step.stdout);
    let applied = match (&applied_document, apply_step.exit) {
        (Some(Value::Object(document)), 0) => document,
        _ => return Ok(failure(&apply_step, REASON_APPLY_FAILED, summary)),
    };
    let promotions = object_or_empty(applied, "promotions")?;
    let age_boost = object_or_empty(applied, "age_boost")?;
    let promoted = length_of(
        promotions.and_then(|promotions| promotions.get("applied")),
        "apply promotions.applied",
    )?;
    let failed = length_of(
        promotions.and_then(|promotions| promotions.get("failed")),
        "apply promotions.failed",
    )?;
    let age_boost_applied = length_of(
        age_boost.and_then(|age_boost| age_boost.get("applied")),
        "apply age_boost.applied",
    )?;
    let age_boost_failed = length_of(
        age_boost.and_then(|age_boost| age_boost.get("failed")),
        "apply age_boost.failed",
    )?;
    summary.insert(
        "apply".to_owned(),
        json!({
            "exit": apply_step.exit,
            "promoted": promoted,
            "failed": failed,
            "age_boost_applied": age_boost_applied,
            "age_boost_failed": age_boost_failed,
        }),
    );

    let health = if drain_active {
        HEALTH_REVIEW_DRAIN_MODE
    } else {
        HEALTH_PROMOTED
    };
    Ok(json!({
        "ok": failed == 0,
        "health": health,
        "promoted": promoted,
        "steps": summary,
    }))
}

/// Decode one collected stage.
fn read_step(steps: &Map<String, Value>, stage: &str) -> Result<Step, OpsError> {
    let entry = steps
        .get(stage)
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("steps.{stage} must be an object")))?;
    let exit = entry.get("exit").and_then(Value::as_i64).ok_or_else(|| {
        OpsError::invalid_request(format!("steps.{stage}.exit must be an integer"))
    })?;
    Ok(Step {
        exit,
        stdout: text_field(entry, stage, "stdout")?,
        stderr: text_field(entry, stage, "stderr")?,
    })
}

/// Read one optional text stream; `null` and an absent key read as empty.
fn text_field(entry: &Map<String, Value>, stage: &str, field: &str) -> Result<String, OpsError> {
    match entry.get(field) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "steps.{stage}.{field} must be a string or null"
        ))),
    }
}

/// Python's `{"exit": code, **counts(payload, keys)}`: counts lists and
/// objects, passes the rest through, and reports a payload that is not an
/// object as `{"output": "unparsed"}`.
fn counts(stage: &Step, payload: Option<&Value>, keys: &[&str]) -> Value {
    let mut out = Map::new();
    out.insert("exit".to_owned(), json!(stage.exit));
    let Some(Value::Object(payload)) = payload else {
        out.insert("output".to_owned(), json!("unparsed"));
        return Value::Object(out);
    };
    for key in keys {
        let counted = match payload.get(*key) {
            Some(Value::Array(items)) => json!(items.len()),
            Some(Value::Object(fields)) => json!(fields.len()),
            Some(other) => other.clone(),
            None => Value::Null,
        };
        out.insert((*key).to_owned(), counted);
    }
    Value::Object(out)
}

/// The bounded failure document Python returns for a failed selector/apply step.
fn failure(stage: &Step, reason: &str, steps: Map<String, Value>) -> Value {
    json!({
        "ok": false,
        "reason": reason,
        "exit": stage.exit,
        "detail": bounded_detail(stage),
        "steps": steps,
    })
}

/// Python's `(err or out)[-400:]` over the collected streams.
fn bounded_detail(stage: &Step) -> String {
    let text = if stage.stderr.is_empty() {
        &stage.stdout
    } else {
        &stage.stderr
    };
    let count = text.chars().count();
    if count <= DETAIL_LIMIT {
        return text.clone();
    }
    text.chars().skip(count - DETAIL_LIMIT).collect()
}

/// `payload.get(key)`, with an absent key reading as JSON `null`.
fn echo(payload: &Map<String, Value>, key: &str) -> Value {
    payload.get(key).cloned().unwrap_or(Value::Null)
}

/// Python's `payload.get(key) or {}`: a falsy value reads as an empty object.
fn object_or_empty<'a>(
    payload: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, OpsError> {
    match payload.get(key) {
        Some(Value::Object(fields)) => Ok(Some(fields)),
        Some(value) if !truthy(Some(value)) => Ok(None),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be an object"
        ))),
        None => Ok(None),
    }
}

/// Python's `len(value or [])` over the shapes a step reports.
fn length_of(value: Option<&Value>, field: &str) -> Result<usize, OpsError> {
    match value {
        None => Ok(0),
        Some(Value::Array(items)) => Ok(items.len()),
        Some(Value::Object(fields)) => Ok(fields.len()),
        Some(Value::String(text)) => Ok(text.chars().count()),
        Some(value) if !truthy(Some(value)) => Ok(0),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a list, an object or a string"
        ))),
    }
}

/// Python truthiness of one JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
    }
}

/// Python's `direct_tick_common.json_output`: the whole text as JSON, else the
/// last line that is a JSON object.
pub fn json_output(text: &str) -> Option<Value> {
    let text = python_strip(text);
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return Some(value);
    }
    splitlines(text)
        .into_iter()
        .rev()
        .filter_map(|line| {
            let line = python_strip(line);
            line.starts_with('{').then_some(line)
        })
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
}

/// Python's `str.strip()`, which also strips the `\x1c`-`\x1f` separators that
/// Rust's `trim` keeps.
fn python_strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

/// Python's `str.splitlines()`: `\r\n` counts once, and the other line
/// boundaries include the Unicode separators Rust's `lines` keeps.
fn splitlines(text: &str) -> Vec<&str> {
    const BREAKS: [char; 8] = [
        '\n', '\u{0b}', '\u{0c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
    ];
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let boundary = BREAKS.contains(&ch) || ch == '\u{2029}' || ch == '\r';
        if !boundary {
            continue;
        }
        lines.push(&text[start..index]);
        let mut next = index + ch.len_utf8();
        if ch == '\r' {
            if let Some(&(after, '\n')) = chars.peek() {
                chars.next();
                next = after + 1;
            }
        }
        start = next;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

#[cfg(test)]
mod tests;
