//! Log-aware recommendation ranking and the work-unit aggregate (unstable).
//!
//! This crate ports one deterministic group from
//! `log_aware_token_efficiency_common.py`: `_nearest_rank_percentile`,
//! `summarize_work_unit_events` and `score_log_aware_recommendations`, plus the
//! `format_cost_usd` text the recommendation `evidence` strings print. Every
//! branch, threshold, `rank_key` formula, evidence and suggested-action string
//! matches Python, including the `0.999999` rank epsilon, the boolean-as-int
//! sample rule, the truncating `int(float(rank_key) * boost)` that runs before
//! the descending sort, the `top_n` slice and the stripped `rank_key`.
//!
//! The crate is pure: the request already carries `controller_summary`,
//! `session_join`, `live_samples`, `daemon_health`, `work_unit_summary` and
//! `agent_task_attribution` in the shape the vault wrapper built them. No file,
//! `~/.multica` or Multica access happens here, and Python stays authoritative
//! until a separate owner decision switches a controller.
//!
//! One boundary is worth naming: a JSON object reaches the crate through
//! `serde_json::Value`, whose map keeps keys sorted, while Python keeps them in
//! insertion order. The recommendation list is built by iterating
//! `controller_summary` and `window_error_code_counts`, so ties in `rank_key`
//! resolve in stored key order here and in insertion order in Python. The vault
//! wrapper builds `controller_summary` by iterating `sorted(controller_counts)`,
//! which is the same order, and the parity fixtures keep those maps sorted.

use std::collections::BTreeMap;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};

/// Message for a request the port cannot interpret, as in the other ports.
const MALFORMED: &str = "malformed input value";

/// `controller_boost` from `score_log_aware_recommendations`.
const CONTROLLER_BOOST: [(&str, f64); 2] = [
    ("review-feedback-harvester", 1.25),
    ("coderabbit-monitor", 1.15),
];

/// `error_actions` from `score_log_aware_recommendations`, in module order.
const ERROR_ACTIONS: [(&str, &str, &str); 4] = [
    (
        "usage_limit_reached",
        "provider_usage_limit",
        "Preflight provider quota and keep capped providers out of scheduled routing until a one-run canary succeeds.",
    ),
    (
        "module_export_mismatch",
        "bundle_dependency_failure",
        "Pin compatible bundle dependencies, run bundle smoke tests, then canary one work agent.",
    ),
    (
        "idle_watchdog_timeout",
        "agent_idle_timeout",
        "Split oversized work units and inspect the last productive-progress signal before increasing timeouts.",
    ),
    (
        "pi_exit_status_1",
        "opaque_pi_exit",
        "Capture a bounded exit reason before retrying; generic exit status 1 is not actionable telemetry.",
    ),
];

/// The findings that become `daemon_health_action` when they are not downgraded.
const DAEMON_ACTION_CODES: [&str; 3] = [
    "daemon_reconnect_loop",
    "daemon_error_noise",
    "daemon_not_running",
];

/// Handle one request document and return the Python-shaped result.
///
/// Every request is an object with an `op` string; the operation table is in
/// the crate `README.md`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "nearest_rank_percentile" => nearest_rank_percentile_request(object),
        "summarize_work_unit_events" => {
            let events = required_array(object, "events")?;
            summarize_work_unit_events(events)
        }
        "score_log_aware_recommendations" => score_request(object),
        _ => Err(OpsError::invalid_request(format!("unknown op: {op}"))),
    }
}

// ------------------------------------------------------------------ requests

fn required_array<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a [Value], OpsError> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an array")))
}

fn required_object<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    object
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be an object")))
}

/// An optional object argument: absent and `null` both mean Python's `None`.
fn optional_object<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, OpsError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(fields)) => Ok(Some(fields)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{key} must be an object"
        ))),
    }
}

/// `(container or {}).get(key)` for an optional object nested one level down.
fn nested_object<'a>(
    container: Option<&'a Map<String, Value>>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, OpsError> {
    match container {
        None => Ok(None),
        Some(container) => optional_object(container, key),
    }
}

fn nearest_rank_percentile_request(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let values = required_array(object, "values")?;
    let mut integers = Vec::with_capacity(values.len());
    for value in values {
        integers.push(python_int_value(value)?);
    }
    let percentile = match object.get("percentile") {
        Some(Value::Number(number)) => number
            .as_f64()
            .ok_or_else(|| OpsError::invalid_request("percentile must be a number"))?,
        Some(_) => return Err(OpsError::invalid_request("percentile must be a number")),
        None => return Err(OpsError::invalid_request("percentile must be a number")),
    };
    int_value(nearest_rank_percentile(&integers, percentile))
}

fn score_request(object: &Map<String, Value>) -> Result<Value, OpsError> {
    let controller_summary = required_object(object, "controller_summary")?;
    let session_join = optional_object(object, "session_join")?;
    let live_samples = optional_object(object, "live_samples")?;
    let daemon_health = optional_object(object, "daemon_health")?;
    let work_unit_summary = optional_object(object, "work_unit_summary")?;
    let agent_task_attribution = optional_object(object, "agent_task_attribution")?;
    let top_n = match object.get("top_n") {
        None | Some(Value::Null) => 10_i128,
        Some(value) => python_int_value(value)?,
    };
    if top_n < 0 {
        return Err(OpsError::invalid_request("top_n must not be negative"));
    }
    let top_n = usize::try_from(top_n).unwrap_or(usize::MAX);
    score_log_aware_recommendations(
        controller_summary,
        session_join,
        live_samples,
        daemon_health,
        work_unit_summary,
        agent_task_attribution,
        top_n,
    )
}

// ------------------------------------------------------- nearest rank (p95)

/// `_nearest_rank_percentile`: `max(0, int(value))` per value, then
/// `max(1, min(len, int(percentile * len + 0.999999)))`, and `0` when empty.
///
/// The epsilon is load-bearing: `[1, 2, 3, 4, 5]` at 0.95 ranks 5 in Python and
/// would rank 4 without it.
fn nearest_rank_percentile(values: &[i128], percentile: f64) -> i128 {
    if values.is_empty() {
        return 0;
    }
    let mut ordered: Vec<i128> = values.iter().map(|value| (*value).max(0)).collect();
    ordered.sort_unstable();
    let length = ordered.len() as f64;
    let rank = (percentile.mul_add(length, 0.999_999)).trunc();
    let clamped = rank.max(1.0).min(length);
    ordered[clamped as usize - 1]
}

// -------------------------------------------------- work-unit event aggregate

fn summarize_work_unit_events(events: &[Value]) -> Result<Value, OpsError> {
    let mut terminal_counts: BTreeMap<String, i128> = BTreeMap::new();
    let mut kind_counts: BTreeMap<String, i128> = BTreeMap::new();
    let mut stall_reason_counts: BTreeMap<String, i128> = BTreeMap::new();
    let mut durations: Vec<i128> = Vec::new();
    let mut message_counts: Vec<i128> = Vec::new();
    let mut override_count: i128 = 0;
    let mut admission_split_required_count: i128 = 0;
    for event in events {
        let event = event
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        let signal = stripped_text(event.get("work_unit_terminal_signal"))?;
        if !signal.is_empty() {
            *terminal_counts.entry(signal).or_insert(0) += 1;
        }
        let kind = stripped_text(event.get("work_unit_kind"))?;
        if !kind.is_empty() {
            *kind_counts.entry(kind).or_insert(0) += 1;
        }
        let reason = stripped_text(event.get("stall_reason_code"))?;
        if !reason.is_empty() {
            *stall_reason_counts.entry(reason).or_insert(0) += 1;
        }
        // `event.get("work_unit_override") is True`: only a literal JSON true.
        if matches!(event.get("work_unit_override"), Some(Value::Bool(true))) {
            override_count += 1;
        }
        admission_split_required_count +=
            python_int_or_zero(event.get("work_unit_split_required_count"))?;
        for (field, target) in [
            ("run_duration_seconds", &mut durations),
            ("message_count", &mut message_counts),
        ] {
            if let Some(value) = event.get(field) {
                // `isinstance(value, (int, float)) and value >= 0`: booleans are
                // ints in Python, so a JSON true counts as 1 and false as 0.
                if let Some(number) = python_sample_value(value) {
                    if number >= 0 {
                        target.push(number);
                    }
                }
            }
        }
    }
    Ok(json!({
        "terminal_signal_counts": counts_value(&terminal_counts)?,
        "work_unit_kind_counts": counts_value(&kind_counts)?,
        "stall_reason_counts": counts_value(&stall_reason_counts)?,
        "override_count": int_value(override_count)?,
        "admission_split_required_count": int_value(admission_split_required_count)?,
        "run_duration_sample_count": int_value(i128::try_from(durations.len()).unwrap_or(i128::MAX))?,
        "run_duration_p95_seconds": int_value(nearest_rank_percentile(&durations, 0.95))?,
        "run_duration_max_seconds": int_value(durations.iter().copied().max().unwrap_or(0))?,
        "message_count_sample_count": int_value(i128::try_from(message_counts.len()).unwrap_or(i128::MAX))?,
        "message_count_p95": int_value(nearest_rank_percentile(&message_counts, 0.95))?,
        "message_count_max": int_value(message_counts.iter().copied().max().unwrap_or(0))?,
    }))
}

fn counts_value(counts: &BTreeMap<String, i128>) -> Result<Value, OpsError> {
    let mut fields = Map::new();
    for (key, count) in counts {
        fields.insert(key.clone(), int_value(*count)?);
    }
    Ok(Value::Object(fields))
}

/// `str(value or "").strip()` for a work-unit event field.
fn stripped_text(value: Option<&Value>) -> Result<String, OpsError> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    if !is_truthy(value) {
        return Ok(String::new());
    }
    Ok(python_text(value)?.trim().to_owned())
}

/// `int(value)` for a `run_duration_seconds` / `message_count` sample, or
/// `None` when Python's `isinstance(value, (int, float))` is false.
fn python_sample_value(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(flag) => Some(i128::from(u8::from(*flag))),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Some(i128::from(integer))
            } else if let Some(integer) = number.as_u64() {
                Some(i128::from(integer))
            } else {
                number
                    .as_f64()
                    .filter(|float| float.is_finite())
                    .map(|float| float.trunc() as i128)
            }
        }
        _ => None,
    }
}

// ------------------------------------------------------------------- scoring

/// One ranked recommendation before the `top_n` slice.
struct Recommendation {
    rank_key: i128,
    controller: String,
    kind: &'static str,
    evidence: String,
    suggested_action: String,
}

impl Recommendation {
    fn new(
        rank_key: i128,
        controller: impl Into<String>,
        kind: &'static str,
        evidence: String,
        suggested_action: impl Into<String>,
    ) -> Self {
        Self {
            rank_key,
            controller: controller.into(),
            kind,
            evidence,
            suggested_action: suggested_action.into(),
        }
    }
}

fn score_log_aware_recommendations(
    controller_summary: &Map<String, Value>,
    session_join: Option<&Map<String, Value>>,
    live_samples: Option<&Map<String, Value>>,
    daemon_health: Option<&Map<String, Value>>,
    work_unit_summary: Option<&Map<String, Value>>,
    agent_task_attribution: Option<&Map<String, Value>>,
    top_n: usize,
) -> Result<Value, OpsError> {
    let mut recommendations: Vec<Recommendation> = Vec::new();
    for (controller, data) in controller_summary {
        let data = data
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        if let Some(tokens) = data.get("total_tokens").filter(|value| is_truthy(value)) {
            recommendations.push(Recommendation::new(
                python_int_value(tokens)?,
                controller.as_str(),
                "token_hotspot",
                format!(
                    "total_tokens={} cost={}",
                    python_text(tokens)?,
                    format_cost_usd(data.get("estimated_cost_usd"))?
                ),
                "Move deterministic extraction/checks before LLM; record token usage per run until slope drops.",
            ));
        }
        let no_candidate_count = field_int(data, "no_candidate_count", 0)?;
        let no_candidate_rate = field_float(data, "no_candidate_rate", 0.0)?;
        if no_candidate_count >= 10 && no_candidate_rate >= 0.5 {
            recommendations.push(Recommendation::new(
                python_int_value(
                    data.get("no_candidate_count")
                        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?,
                )?,
                controller.as_str(),
                "no_candidate_churn",
                format!(
                    "no_candidate={} rate={}",
                    python_text(
                        data.get("no_candidate_count")
                            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?
                    )?,
                    python_text(
                        data.get("no_candidate_rate")
                            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?
                    )?
                ),
                "Add script prefilter/cooldown so empty scans stop before agent prompt.",
            ));
        }
        if field_int(data, "duplicate_prevented_count", 0)? >= 3 {
            recommendations.push(Recommendation::new(
                python_int_value(
                    data.get("duplicate_prevented_count")
                        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?,
                )?,
                controller.as_str(),
                "duplicate_cache_opportunity",
                format!(
                    "duplicate_prevented={}",
                    python_text(
                        data.get("duplicate_prevented_count")
                            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?
                    )?
                ),
                "Persist same_scope_key skip cache and check it before expensive scans.",
            ));
        }
        if field_int(data, "max_issues_scanned", 0)? >= 50 {
            recommendations.push(Recommendation::new(
                python_int_value(
                    data.get("max_issues_scanned")
                        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?,
                )?,
                controller.as_str(),
                "scan_budget_hotspot",
                format!(
                    "max_issues_scanned={} avg={}",
                    python_text(
                        data.get("max_issues_scanned")
                            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?
                    )?,
                    match data.get("avg_issues_scanned") {
                        Some(value) => python_text(value)?,
                        None => "None".to_owned(),
                    }
                ),
                "Tighten page budget and early-stop on enough evidence/no open PRs.",
            ));
        }
        if controller == "coderabbit-monitor" {
            let prefilter_skips = python_int_or_zero(data.get("prefilter_skip_count"))?;
            let github_checked = python_int_or_zero(data.get("github_prs_checked_total"))?;
            let prs_checked = python_int_or_zero(data.get("prs_checked_total"))?;
            let github_avoided = (prs_checked - github_checked).max(0);
            if prefilter_skips != 0 {
                let evidence = format!(
                    "prefilter_skips={prefilter_skips} github_prs_checked={github_checked} github_checks_avoided={github_avoided}"
                );
                let (kind, action) = if prefilter_skips >= 5 && github_checked <= prefilter_skips {
                    (
                        "coderabbit_prefilter_effective",
                        "Tighten or measure the CodeRabbit cooldown window now that prefilter is skipping scans.",
                    )
                } else {
                    (
                        "coderabbit_prefilter_measurement",
                        "Keep measuring prefilter_skip_count against github_prs_checked before adding more filters.",
                    )
                };
                recommendations.push(Recommendation::new(
                    prefilter_skips,
                    controller.as_str(),
                    kind,
                    evidence,
                    action,
                ));
            }
        }
        if controller == "review-feedback-harvester" {
            let cooldown_skip_count = python_int_or_zero(data.get("cooldown_skip_count"))?;
            if cooldown_skip_count >= 3 {
                recommendations.push(Recommendation::new(
                    python_int_value(
                        data.get("cooldown_skip_count")
                            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?,
                    )?,
                    controller.as_str(),
                    "handoff_cooldown_effective",
                    format!(
                        "cooldown_skip_count={}",
                        python_text(
                            data.get("cooldown_skip_count")
                                .ok_or_else(|| OpsError::invalid_request(MALFORMED))?
                        )?
                    ),
                    "Clean-handoff cooldown is reducing repeat assessments; keep monitoring harvester token slope.",
                ));
            }
        }
    }

    if let Some(orphans) = session_join
        .and_then(|join| join.get("orphan_session_count"))
        .filter(|value| is_truthy(value))
    {
        recommendations.push(Recommendation::new(
            python_int_value(orphans)?,
            "session-inventory",
            "orphan_sessions",
            format!("orphan_session_count={}", python_text(orphans)?),
            "Record missing feedback events for high-token local sessions.",
        ));
    }

    for sample in optional_array(live_samples, "samples")? {
        let sample = sample
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        let Some(mismatch) = sample
            .get("usage_mismatch")
            .filter(|value| is_truthy(value))
        else {
            continue;
        };
        let mismatch = mismatch
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        let live = python_int_or_zero(mismatch.get("live_total_tokens"))?;
        let local = python_int_or_zero(mismatch.get("local_total_tokens"))?;
        recommendations.push(Recommendation::new(
            (live - local).abs(),
            match sample.get("issue_key").filter(|value| is_truthy(value)) {
                Some(value) => python_text(value)?,
                None => "live-usage".to_owned(),
            },
            "live_local_usage_mismatch",
            python_json_dumps_sorted(&Value::Object(mismatch.clone()))?,
            "Compare live issue usage with local session_file totals before changing routing.",
        ));
    }

    let log_counts = nested_object(daemon_health, "log_counts")?;
    for finding in optional_array(daemon_health, "findings")? {
        let finding = finding
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        let detail = python_json_dumps_sorted(&match finding.get("detail") {
            Some(value) if is_truthy(value) => value.clone(),
            _ => json!({}),
        })?;
        if finding.get("downgraded").is_some_and(is_truthy) {
            let warning = match log_counts.and_then(|counts| counts.get("warning")) {
                Some(value) => python_int_value(value)?,
                None => 1,
            };
            recommendations.push(Recommendation::new(
                warning,
                "workflow-health-audit",
                "daemon_health_noise",
                detail,
                "Revalidate any historical downgrade against this host's runtime identity; remote availability alone is not proof.",
            ));
        } else if finding
            .get("code")
            .and_then(Value::as_str)
            .is_some_and(|code| DAEMON_ACTION_CODES.contains(&code))
        {
            let rank_key = match log_counts.and_then(|counts| counts.get("error")) {
                Some(value) if is_truthy(value) => python_int_value(value)?,
                _ => match log_counts.and_then(|counts| counts.get("reconnect")) {
                    Some(value) if is_truthy(value) => python_int_value(value)?,
                    _ => 1,
                },
            };
            let suggested_action = match finding.get("suggested_action") {
                Some(value) if is_truthy(value) => python_text(value)?,
                _ => "Inspect daemon health before changing controllers.".to_owned(),
            };
            recommendations.push(Recommendation::new(
                rank_key,
                "workflow-health-audit",
                "daemon_health_action",
                detail,
                suggested_action,
            ));
        }
    }

    let terminal_counts = nested_object(work_unit_summary, "terminal_signal_counts")?;
    let split_required =
        python_int_or_zero(terminal_counts.and_then(|counts| counts.get("split_required")))?;
    let admission_split_required_count = python_int_or_zero(
        work_unit_summary.and_then(|summary| summary.get("admission_split_required_count")),
    )?;
    let split_pressure = split_required + admission_split_required_count;
    if split_pressure != 0 {
        recommendations.push(Recommendation::new(
            split_pressure,
            "todo-runner",
            "work_unit_split_pressure",
            format!("split_required={split_pressure}"),
            "Split repeated mixed scopes at issue authoring time and keep each run to one verification path.",
        ));
    }
    let stalled = python_int_or_zero(terminal_counts.and_then(|counts| counts.get("stalled")))?;
    if stalled != 0 {
        let message_p95 =
            match work_unit_summary.and_then(|summary| summary.get("message_count_p95")) {
                Some(value) => python_text(value)?,
                None => "0".to_owned(),
            };
        recommendations.push(Recommendation::new(
            stalled * 2,
            "productive-progress-watchdog",
            "productive_stall",
            format!("stalled={stalled} message_p95={message_p95}"),
            "Quarantine repeated stalls and split recovery into reproduce, patch, and focused QA units.",
        ));
    }

    let attribution = agent_task_attribution;
    for row in optional_array(attribution, "agent_summary")?.iter().take(3) {
        let row = row
            .as_object()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
        let cost_share = field_float(row, "cost_share", 0.0)?;
        if cost_share < 0.1 {
            continue;
        }
        recommendations.push(Recommendation::new(
                python_int_or_zero(row.get("total_tokens"))?,
                match row.get("agent").filter(|value| is_truthy(value)) {
                    Some(value) => python_text(value)?,
                    None => "agent-task-attribution".to_owned(),
                },
                "agent_cost_hotspot",
                format!(
                    "cost=${} share={} cost_per_completion=${}",
                    match row.get("estimated_cost_usd") {
                        Some(value) => python_text(value)?,
                        None => "0".to_owned(),
                    },
                    python_float_repr(cost_share),
                    match row.get("cost_per_mapped_completion_usd") {
                        Some(value) => python_text(value)?,
                        None => "None".to_owned(),
                    }
                ),
                "Compare role fit and rework before changing model or extensions; canary one routing or bundle axis at a time.",
            ));
    }
    if let Some(attribution) = attribution.filter(|attribution| !attribution.is_empty()) {
        let matched_token_rate = field_float(attribution, "matched_token_rate", 0.0)?;
        if matched_token_rate < 0.9 {
            recommendations.push(Recommendation::new(
                python_int_or_zero(attribution.get("unmatched_tokens"))?,
                "agent-task-attribution",
                "agent_attribution_gap",
                format!(
                    "matched_token_rate={} unmatched_tokens={}",
                    match attribution.get("matched_token_rate") {
                        Some(value) => python_text(value)?,
                        None => "0".to_owned(),
                    },
                    match attribution.get("unmatched_tokens") {
                        Some(value) => python_text(value)?,
                        None => "0".to_owned(),
                    }
                ),
                "Repair task result.session_id coverage before using agent cost to change routing.",
            ));
        }
    }
    if let Some(counts) = nested_object(agent_task_attribution, "window_error_code_counts")? {
        for (error_code, count_value) in counts {
            let count = python_int_or_zero(Some(count_value))?;
            if count < 3 {
                continue;
            }
            let Some((_, kind, action)) =
                ERROR_ACTIONS.iter().find(|(code, _, _)| code == error_code)
            else {
                continue;
            };
            recommendations.push(Recommendation::new(
                count * 1_000_000,
                "agent-task-attribution",
                kind,
                format!("error_code={error_code} count={count}"),
                *action,
            ));
        }
    }

    // `int(float(rank_key) * boost)` runs before the sort, so truncation (not
    // rounding) decides the order a boosted row lands in.
    for item in &mut recommendations {
        let boost = CONTROLLER_BOOST
            .iter()
            .find(|(controller, _)| *controller == item.controller)
            .map_or(1.0, |(_, boost)| *boost);
        item.rank_key = (item.rank_key as f64 * boost).trunc() as i128;
    }
    recommendations.sort_by_key(|item| std::cmp::Reverse(item.rank_key));
    recommendations.truncate(top_n);

    let mut rows = Vec::with_capacity(recommendations.len());
    for item in recommendations {
        rows.push(json!({
            "controller": item.controller,
            "kind": item.kind,
            "evidence": item.evidence,
            "suggested_action": item.suggested_action,
        }));
    }
    Ok(Value::Array(rows))
}

/// `(container or {}).get(key) or []` for the optional nested arrays.
fn optional_array<'a>(
    container: Option<&'a Map<String, Value>>,
    key: &str,
) -> Result<&'a [Value], OpsError> {
    let Some(container) = container else {
        return Ok(&[]);
    };
    match container.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items.as_slice()),
        Some(value) if !is_truthy(value) => Ok(&[]),
        Some(_) => Err(OpsError::invalid_request(format!("{key} must be an array"))),
    }
}

// -------------------------------------------------------------- Python numbers

/// Python truthiness for a JSON value.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Python `str(value)` for the scalars a telemetry row can carry.
fn python_text(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(flag) => Ok(if *flag { "True" } else { "False" }.to_owned()),
        Value::Null => Ok("None".to_owned()),
        Value::Number(number) => Ok(number_text(number)),
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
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

/// Python `repr(float)`: shortest round-trip digits with Python's fixed and
/// exponent notation thresholds.
fn python_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let mut out = String::new();
    if value.is_sign_negative() {
        out.push('-');
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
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
    let magnitude = exponent.unsigned_abs();
    if magnitude < 10 {
        out.push('0');
    }
    out.push_str(&magnitude.to_string());
    out
}

/// Python `int(value)` for a counter field.
fn python_int_value(value: &Value) -> Result<i128, OpsError> {
    match value {
        Value::Bool(flag) => Ok(i128::from(u8::from(*flag))),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                Ok(i128::from(integer))
            } else if let Some(integer) = number.as_u64() {
                Ok(i128::from(integer))
            } else if let Some(float) = number.as_f64() {
                if float.is_finite() {
                    Ok(float.trunc() as i128)
                } else {
                    Err(OpsError::invalid_request(MALFORMED))
                }
            } else {
                Err(OpsError::invalid_request(MALFORMED))
            }
        }
        Value::String(text) => {
            parse_int_text(text).ok_or_else(|| OpsError::invalid_request(MALFORMED))
        }
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

/// Python `int(value or 0)` for an optional counter field.
fn python_int_or_zero(value: Option<&Value>) -> Result<i128, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(value) if !is_truthy(value) => Ok(0),
        Some(value) => python_int_value(value),
    }
}

/// Python `int(text)`: surrounding ASCII whitespace, an optional sign, digits,
/// and single underscores between digits. Anything else is rejected.
fn parse_int_text(text: &str) -> Option<i128> {
    let trimmed = text.trim_matches(|character: char| character.is_ascii_whitespace());
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_underscore = false;
    for (index, character) in digits.char_indices() {
        if character == '_' {
            if index == 0 || previous_underscore {
                return None;
            }
            previous_underscore = true;
            continue;
        }
        if !character.is_ascii_digit() {
            return None;
        }
        previous_underscore = false;
        value = value.checked_mul(10)?;
        value = value.checked_add(i128::from(character as u8 - b'0'))?;
    }
    if previous_underscore {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// Python `float(value or 0)` for a numeric field: 0 for absent and falsy
/// values, 1.0/0.0 for booleans, `float(text)` for numeric text.
fn field_float(object: &Map<String, Value>, key: &str, default: f64) -> Result<f64, OpsError> {
    let Some(value) = object.get(key) else {
        return Ok(default);
    };
    if !is_truthy(value) {
        return Ok(0.0);
    }
    match value {
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| OpsError::invalid_request(MALFORMED)),
        Value::String(text) => text
            .trim_matches(|character: char| character.is_ascii_whitespace())
            .parse::<f64>()
            .map_err(|_| OpsError::invalid_request(MALFORMED)),
        _ => Err(OpsError::invalid_request(MALFORMED)),
    }
}

/// `data.get(key, default)` as a Python int, i.e. the threshold comparisons.
fn field_int(object: &Map<String, Value>, key: &str, default: i128) -> Result<i128, OpsError> {
    match object.get(key) {
        None => Ok(default),
        Some(value) => python_int_value(value),
    }
}

// ------------------------------------------------------------ cost formatting

/// `format_cost_usd`: `"unknown"` for a missing value, otherwise `$` and the
/// Python text of the value.
fn format_cost_usd(value: Option<&Value>) -> Result<String, OpsError> {
    match value {
        None | Some(Value::Null) => Ok("unknown".to_owned()),
        Some(value) => Ok(format!("${}", python_text(value)?)),
    }
}

// ------------------------------------------------------------ Python json.dumps

/// `json.dumps(value, ensure_ascii=False, sort_keys=True)`: Python's separators
/// (`, ` and `: `), sorted object keys and Python float repr, with non-ASCII
/// characters kept as they are.
fn python_json_dumps_sorted(value: &Value) -> Result<String, OpsError> {
    let mut out = String::new();
    write_python_json(value, &mut out)?;
    Ok(out)
}

fn write_python_json(value: &Value, out: &mut String) -> Result<(), OpsError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number_text(number)),
        Value::String(text) => out.push_str(&python_json_string(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                write_python_json(item, out)?;
            }
            out.push(']');
        }
        Value::Object(fields) => {
            out.push('{');
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort();
            for (index, key) in keys.iter().enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str(&python_json_string(key));
                out.push_str(": ");
                write_python_json(&fields[*key], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// Python's `json` string body: quote, backslash and the control characters
/// escaped, everything else written as it is.
fn python_json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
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
    out
}

fn int_value(value: i128) -> Result<Value, OpsError> {
    i64::try_from(value)
        .map(|value| json!(value))
        .map_err(|_| OpsError::failed("integer out of range"))
}
