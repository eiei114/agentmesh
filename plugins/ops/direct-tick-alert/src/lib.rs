//! Read-only classification and card text for direct controller ticks.
//!
//! Python stays the authority (`alert-direct-tick-health.py` in the vault).
//! This crate ports only the deterministic decision: which rows alert, the
//! `work-flow` and `review-coverage` pseudo-controller rows, the gap sentence
//! and the three card shapes. It opens no card, cancels no run, writes no
//! state and never calls Multica; every Multica read and mutation, the run
//! list, the state file and the throttle stay with the vault controller.
//!
//! The caller supplies what the Python function would have loaded: the policy,
//! the rows `repair-flow-stall.ledger_rows()` returned, the review-coverage
//! audit and the stored `native_work_seen_at`. `flow_row` evaluates the stall
//! through the already-ported [`agentmesh_ops_repair_flow_stall::flow_status`],
//! exactly as the Python function calls `repair-flow-stall.flow_status`. See
//! `testdata/README.md` for the wire shape of each operation and for the
//! boundaries it accepts.

use agentmesh_ops_kit::OpsError;
use agentmesh_ops_repair_flow_stall::{flow_status, Stamp};
use serde_json::{json, Map, Value};

/// Pseudo controller for the flow stall (`repair-flow-stall.py`), not a tick.
pub const FLOW: &str = "work-flow";
/// Pseudo controller for review coverage (`audit-review-coverage.py`).
pub const COVERAGE: &str = "review-coverage";
/// A review-coverage audit older than this is `degraded`, not `failing`.
pub const COVERAGE_STALE_HOURS: i64 = 3;
/// Next action for the flow-stall card.
pub const FLOW_NEXT_ACTION: &str =
    "work-queue tick の ledger の flow_repair を見て、stall repair が出したジョブの結果と、attempts_exhausted・needs_human で止まっている保留を判断する。";
/// Repair steps for a stopped tick, appended to every tick card.
pub const TICK_REPAIR: &str = "自分で直す: (1) `direct-tick-status.py` と ledger の last_failure で原因を特定する。(2) leaf の不具合ならスクリプトをテスト付きで直す。(3) scheduled task が消えた・止まった場合は `pwsh -File 4_Project/Multica-Agent-Strategy/Scripts/register-direct-controller-tasks.ps1` で登録し直す。(4) 次の tick が healthy になったことを確認する。本人に渡すのは secret・課金・物理マシンの操作が要るときだけ。";
/// Next action for the review-coverage card.
pub const COVERAGE_NEXT_ACTION: &str = "`~/.multica/daily-delivery/review-coverage/latest.json` の gaps を見て、PR が review されない原因（delivery の対象外判定・契約 metadata の欠落・conflict の連鎖・review lane の停止）を特定し、制御側を直す。対象外のままでよい PR なら、その PR を閉じるか issue の扱いを決める。";
/// Impact sentence for a controller the `IMPACT` map does not name.
pub const DEFAULT_IMPACT: &str = "この tick が担当する経路が止まります。";

/// What actually stops while one tick is failing, per controller.
pub const IMPACT: [(&str, &str); 3] = [
    (
        "work-queue",
        "todo の起動と work-queue fanout が止まります（review と backlog 昇格は別 tick が続けます）。",
    ),
    (
        "backlog-promoter",
        "backlog から todo への昇格が止まります（todo の起動と review は別 tick が続けます）。",
    ),
    (
        "review-sentinel",
        "独立レビュー・thread 解決・review 対象 PR の merge が止まります（todo の起動と backlog 昇格は別 tick が続けます）。",
    ),
];

const MICROS_PER_HOUR: i128 = 3_600_000_000;

/// Consecutive failures a controller needs before `failing` alerts.
///
/// The 10-minute `work-queue` tick needs six so one transient hour of API
/// errors does not page the owner; an hourly controller needs three.
#[must_use]
pub fn min_streak(controller: &str) -> i64 {
    match controller {
        "work-queue" => 6,
        FLOW => 1,
        COVERAGE => 2,
        _ => 3,
    }
}

fn impact(controller: &str) -> &'static str {
    IMPACT
        .iter()
        .find(|(name, _)| *name == controller)
        .map_or(DEFAULT_IMPACT, |(_, sentence)| *sentence)
}

// Python truthiness, used wherever the source reads `value or fallback`.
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

// Any Python number, booleans included.
fn numeric(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Bool(flag)) => Some(if *flag { 1.0 } else { 0.0 }),
        Some(Value::Number(number)) => number.as_f64(),
        _ => None,
    }
}

// An integral JSON number; the policy owns `stall_minutes` as an integer.
fn integer(value: Option<&Value>) -> Option<i64> {
    let number = value?.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= 9e15).then_some(number as i64)
}

// Python `int(value)` over the scalar shapes the controller rows carry.
fn python_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn object<'a>(value: &'a Value, name: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an object")))
}

fn required<'a>(row: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    row.get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("row.{key} is missing")))
}

// Python `str(value)`: strings stay bare, every other scalar is its repr.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

// Python `repr(value)` for the JSON shapes a controller row carries.
//
// `None`, `True`/`False`, numbers and `[...]`/`{...}` containers use the Python
// spelling; strings use Python's quote choice (double quotes when the text
// holds a single quote but no double quote).
fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_repr_string(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr_string(key), py_repr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn py_repr_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

// Python `json.dumps` string escaping with `ensure_ascii=False`.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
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

fn json_scalar(value: &Value) -> String {
    match value {
        Value::String(text) => json_string(text),
        other => other.to_string(),
    }
}

// Python `json.dumps(value, ensure_ascii=False)`: `", "` and `": "`.
//
// `serde_json` keeps object keys sorted, so the text matches Python when the
// Python dict was built in sorted key order.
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
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", json_string(key), python_dumps(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => json_scalar(other),
    }
}

// Python `json.dumps(value, ensure_ascii=False, indent=2)`.
fn python_dumps_indent2(value: &Value) -> String {
    let mut out = String::new();
    write_indented(value, 0, &mut out);
    out
}

fn write_indented(value: &Value, level: usize, out: &mut String) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                out.push_str(&"  ".repeat(level + 1));
                write_indented(item, level + 1, out);
            }
            out.push('\n');
            out.push_str(&"  ".repeat(level));
            out.push(']');
        }
        Value::Object(fields) if !fields.is_empty() => {
            out.push_str("{\n");
            for (index, (key, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push_str(",\n");
                }
                out.push_str(&"  ".repeat(level + 1));
                out.push_str(&json_string(key));
                out.push_str(": ");
                write_indented(item, level + 1, out);
            }
            out.push('\n');
            out.push_str(&"  ".repeat(level));
            out.push('}');
        }
        other => out.push_str(&python_dumps(other)),
    }
}

// Python slicing by code point.
fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// One timestamp through `repair-flow-stall.parse_time()`'s grammar.
///
/// The shared parser accepts CPython's `fromisoformat` spellings, keeps the
/// offset the value arrived with, and reads a value without one as UTC.
#[must_use]
pub fn parse_stamp(text: &str) -> Option<Stamp> {
    Stamp::parse(&text.replace('Z', "+00:00"))
}

// `int(x // 60)` on `timedelta.total_seconds()`: floor, then truncate.
fn whole_minutes(delta_micros: i128) -> i64 {
    let seconds = delta_micros as f64 / 1_000_000.0;
    (seconds / 60.0).floor() as i64
}

/// `needs_alert`: whether this row asks for a card.
///
/// A `stale` or `missing` tick always alerts. `failing` alerts only at or above
/// the controller's `MIN_STREAK`, and a `degraded`, `running` or `healthy` row
/// never does.
///
/// # Errors
///
/// Returns `invalid_request` when the row is not an object, a `failing` row has
/// no controller, or its `consecutive_failures` is not numeric.
pub fn needs_alert(row: &Value) -> Result<bool, OpsError> {
    let row = object(row, "row")?;
    let verdict = row.get("verdict").and_then(Value::as_str).unwrap_or("");
    if verdict == "stale" || verdict == "missing" {
        return Ok(true);
    }
    if verdict != "failing" {
        return Ok(false);
    }
    let controller = row
        .get("controller")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("row.controller must be a string"))?;
    let failures = match row.get("consecutive_failures") {
        None => 0.0,
        Some(value) => numeric(Some(value))
            .ok_or_else(|| OpsError::invalid_request("row.consecutive_failures must be numeric"))?,
    };
    Ok(failures >= min_streak(controller) as f64)
}

/// `outage_key`: the identity of one flow-stall outage.
#[must_use]
pub fn outage_key(row: &Value) -> String {
    let controller = row.get("controller").unwrap_or(&Value::Null);
    let last_tick = row.get("last_tick").unwrap_or(&Value::Null);
    format!("{}:{}", py_str(controller), py_str(last_tick))
}

/// `flow_row`: the stall as a pseudo controller, re-evaluated at `now`.
///
/// `ledger_rows` is the list `repair-flow-stall.ledger_rows()` returned, with
/// `_at`; [`flow_status`] re-evaluates it here. `native_seen` is the last time
/// an agent was observed working. Only a newer value shortens a stall: it
/// lowers `minutes_without_work`, re-checks `stalled` against the policy and
/// replaces `last_work_at`. An older value leaves the ledger's answer alone.
/// A ledger with no rows comes back `healthy` through the source's `no_ledger`
/// path, because a missing ledger is the tick rows' alert.
///
/// # Errors
///
/// Returns `invalid_request` when `stall_minutes` (or the `owner_alert_hours`
/// read once stalled) is not the number the policy holds, and the
/// `flow_status` errors for a row without a readable `_at`.
pub fn flow_row(
    now: Stamp,
    policy: &Map<String, Value>,
    ledger_rows: &[Value],
    native_seen: Option<Stamp>,
) -> Result<Value, OpsError> {
    let stall_minutes = integer(policy.get("stall_minutes"))
        .ok_or_else(|| OpsError::invalid_request("policy.stall_minutes must be an integer"))?;
    let mut status = flow_status(now, ledger_rows, stall_minutes)?;
    // `status.get("minutes_without_work", 0)`: the `no_ledger` short circuit
    // carries no minutes.
    let mut minutes = status
        .get("minutes_without_work")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if let Some(seen) = native_seen {
        if status.get("stalled") == Some(&Value::Bool(true)) {
            let native_minutes = whole_minutes(now.since(seen));
            if native_minutes < minutes {
                minutes = native_minutes;
                status = json!({
                    "stalled": minutes >= stall_minutes,
                    "minutes_without_work": minutes,
                    "last_work_at": seen.isoformat(),
                });
            }
        }
    }
    let verdict = if status.get("stalled") != Some(&Value::Bool(true)) {
        "healthy"
    } else {
        let owner_alert_hours = numeric(policy.get("owner_alert_hours"))
            .ok_or_else(|| OpsError::invalid_request("policy.owner_alert_hours must be numeric"))?;
        if minutes as f64 >= owner_alert_hours * 60.0 {
            "failing"
        } else {
            "degraded"
        }
    };
    Ok(json!({
        "controller": FLOW,
        "verdict": verdict,
        "consecutive_failures": minutes.div_euclid(60),
        "last_tick": status.get("last_work_at").cloned().unwrap_or(Value::Null),
        "last_failure": {
            "reason": format!("{minutes} 分間 todo 起動も fanout dispatch も、作業中の agent もない"),
        },
    }))
}

/// `coverage_row`: review-coverage gaps as a pseudo controller.
///
/// A missing audit, an audit whose `checked_at` is absent or unreadable, and an
/// audit older than [`COVERAGE_STALE_HOURS`] are all `degraded`: they neither
/// open nor close a card. Otherwise `gaps` decide `failing` against `healthy`
/// and `streak` becomes `consecutive_failures`.
///
/// # Errors
///
/// Returns `invalid_request` when `streak` is present but not something Python
/// `int()` accepts; Python would raise the same way.
pub fn coverage_row(now: Stamp, audit: Option<&Value>) -> Result<Value, OpsError> {
    let degraded = json!({
        "controller": COVERAGE,
        "verdict": "degraded",
        "consecutive_failures": 0,
    });
    let Some(Value::Object(audit)) = audit else {
        return Ok(degraded);
    };
    let Some(checked) = audit.get("checked_at").and_then(Value::as_str) else {
        return Ok(degraded);
    };
    let Some(checked_at) = parse_stamp(checked) else {
        return Ok(degraded);
    };
    if now.since(checked_at) > i128::from(COVERAGE_STALE_HOURS) * MICROS_PER_HOUR {
        return Ok(degraded);
    }
    let gaps = audit
        .get("gaps")
        .filter(|value| truthy(Some(value)))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let streak = match audit.get("streak") {
        None => 0,
        Some(value) if !truthy(Some(value)) => 0,
        Some(value) => python_int(value)
            .ok_or_else(|| OpsError::invalid_request("audit.streak must be an integer"))?,
    };
    Ok(json!({
        "controller": COVERAGE,
        "verdict": if truthy(Some(&gaps)) { "failing" } else { "healthy" },
        "consecutive_failures": streak,
        "last_tick": checked,
        "gaps": gaps,
    }))
}

/// `describe_gap`: one review-coverage gap as a sentence.
///
/// # Errors
///
/// Returns `invalid_request` when the gap is not an object, or its
/// `conflicting` member is a scalar Python could not take `len()` of.
pub fn describe_gap(gap: &Value) -> Result<String, OpsError> {
    let gap = object(gap, "gap")?;
    let field = |key: &str| gap.get(key).unwrap_or(&Value::Null);
    match gap.get("kind").and_then(Value::as_str).unwrap_or("") {
        "pr_outside_review" => Ok(format!(
            "{}: {} が review 対象外（{}）",
            py_str(field("key")),
            py_str(field("pr")),
            py_str(field("reason")),
        )),
        "merge_stalled" => Ok(format!(
            "{}: open PR {} 本、最後の merge {}",
            py_str(field("repo")),
            py_str(field("open")),
            if truthy(gap.get("last_merge")) {
                py_str(field("last_merge"))
            } else {
                "なし".to_owned()
            },
        )),
        "conflict_pileup" => {
            // `gap.get("conflicting") or []`: an absent or empty list prints `[]`.
            let conflicting = gap
                .get("conflicting")
                .filter(|value| truthy(Some(value)))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let count = match &conflicting {
                Value::Array(items) => items.len(),
                Value::String(text) => text.chars().count(),
                Value::Object(fields) => fields.len(),
                Value::Null => 0,
                _ => return Err(OpsError::invalid_request("gap.conflicting must be a list")),
            };
            Ok(format!(
                "{}: conflict 中の PR {} 本 {}",
                py_str(field("repo")),
                count,
                py_str(&conflicting),
            ))
        }
        _ => Ok(truncate_chars(
            &python_dumps(&Value::Object(gap.clone())),
            160,
        )),
    }
}

/// `card_text`: the title, next-owner action and body of one alert card.
///
/// Three shapes: review-coverage, flow stall, and every other controller as a
/// stopped tick. The tick body embeds `json.dumps(row, indent=2)`; object key
/// order inside that block is sorted here, so it matches the Python text when
/// the Python row was built in sorted key order.
///
/// # Errors
///
/// Returns `invalid_request` when the row is not an object, has no `controller`
/// string or no `verdict`, or the gaps are not an array.
pub fn card_text(row: &Value, next_action: &str) -> Result<Value, OpsError> {
    let row = object(row, "row")?;
    let name = row
        .get("controller")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("row.controller must be a string"))?;
    let failure = row
        .get("last_failure")
        .filter(|value| truthy(Some(value)))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let failure = failure
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("row.last_failure must be an object"))?;
    let failures = py_str(row.get("consecutive_failures").unwrap_or(&json!(0)));
    let last_tick = match row.get("last_tick") {
        Some(value) if truthy(Some(value)) => py_str(value),
        _ => "なし".to_owned(),
    };

    if name == COVERAGE {
        let gaps = row
            .get("gaps")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let gaps = gaps.as_array().ok_or_else(|| {
            OpsError::invalid_request("row.gaps must be an array for a coverage card")
        })?;
        let title = format!(
            "【要確認】review されない PR・merge 停滞が {} 件あります",
            gaps.len()
        );
        let examples = gaps
            .iter()
            .take(3)
            .map(describe_gap)
            .collect::<Result<Vec<_>, _>>()?;
        let action = format!(
            "tick は healthy だが、PR の review・merge が進まない状態が {failures} 回続いている。制御側の内部作業で、人手の判断は要らない。例: {}",
            examples.join(" / "),
        );
        let lines = gaps
            .iter()
            .take(40)
            .map(|gap| describe_gap(gap).map(|sentence| format!("- {sentence}")))
            .collect::<Result<Vec<_>, _>>()?;
        let body = format!(
            "{action}\n\n{}\n\n次の一手: {COVERAGE_NEXT_ACTION}\n\nこのカードは `alert-direct-tick-health.py` が作成し、gaps が0件になると自動で閉じます。\n",
            lines.join("\n"),
        );
        return Ok(json!([title, action, body]));
    }

    if name == FLOW {
        let title = format!("【要確認】AI 作業が {failures} 時間起動していません");
        let action = format!(
            "tick は動いているが、{failures} 時間 AI 作業が起動していない（最終起動 {last_tick}）。制御側の内部作業で、人手の判断は要らない。自動の stall repair では解消しきれていない。"
        );
        let body = format!(
            "{action}\n\n次の一手: {FLOW_NEXT_ACTION}\n\nこのカードは `alert-direct-tick-health.py` が作成し、作業の起動が戻ると自動で閉じます。\n"
        );
        return Ok(json!([title, action, body]));
    }

    let verdict = py_str(required(row, "verdict")?);
    let reason = truncate_chars(
        &py_str(
            failure
                .get("reason")
                .filter(|value| truthy(Some(value)))
                .unwrap_or(&json!("-")),
        ),
        160,
    );
    let title = format!("【要確認】{name} tick が止まっています（{verdict}）");
    let action = format!(
        "{name} tick が {verdict} です（連続失敗 {failures} 回、最終 tick {last_tick}）。理由: {reason}。{} 制御側の内部作業で、AI が自分で直す。",
        impact(name),
    );
    let body = format!(
        "{action}\n\n確認: `python -X utf8 4_Project/Multica-Agent-Strategy/Scripts/direct-tick-status.py`\n次の一手: {next_action}\n{TICK_REPAIR}\n\nこのカードは `alert-direct-tick-health.py` が作成し、tick が healthy に戻ると自動で閉じます。\n\n```json\n{}\n```\n",
        truncate_chars(&python_dumps_indent2(&Value::Object(row.clone())), 2500),
    );
    Ok(json!([title, action, body]))
}

fn now_of(request: &Map<String, Value>) -> Result<Stamp, OpsError> {
    request
        .get("now")
        .and_then(Value::as_str)
        .and_then(parse_stamp)
        .ok_or_else(|| OpsError::invalid_request("now must be an ISO timestamp"))
}

fn stored_stamp(value: Option<&Value>, name: &str) -> Result<Option<Stamp>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => parse_stamp(text)
            .map(Some)
            .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an ISO timestamp"))),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{name} must be an ISO timestamp"
        ))),
    }
}

/// Dispatch one JSON request without consulting any external state.
///
/// `operation` selects the ported function: `needs_alert` and `outage_key`
/// read `row`, `flow_row` reads `now`, `policy`, `ledger_rows` and
/// `native_seen`, `coverage_row` reads `now` and `audit`, `describe_gap` reads
/// `gap`, and `card_text` reads `row` and `next_action`.
///
/// # Errors
///
/// Returns `invalid_request` for an unknown operation or a request that does
/// not match the shape the selected operation reads.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = object(&request, "request")?;
    let field = |name: &str| {
        request
            .get(name)
            .cloned()
            .ok_or_else(|| OpsError::invalid_request(format!("{name} is missing")))
    };
    match request.get("operation").and_then(Value::as_str) {
        Some("needs_alert") => Ok(json!(needs_alert(&field("row")?)?)),
        Some("outage_key") => Ok(json!(outage_key(&field("row")?))),
        Some("flow_row") => {
            let policy_value = field("policy")?;
            let policy = object(&policy_value, "policy")?;
            let ledger = request
                .get("ledger_rows")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("ledger_rows must be an array"))?;
            let native_seen = stored_stamp(request.get("native_seen"), "native_seen")?;
            flow_row(now_of(request)?, policy, ledger, native_seen)
        }
        Some("coverage_row") => {
            let audit = request.get("audit").cloned().unwrap_or(Value::Null);
            let audit = (!matches!(audit, Value::Null)).then_some(audit);
            coverage_row(now_of(request)?, audit.as_ref())
        }
        Some("describe_gap") => Ok(json!(describe_gap(&field("gap")?)?)),
        Some("card_text") => {
            let next_action = request
                .get("next_action")
                .and_then(Value::as_str)
                .unwrap_or("");
            card_text(&field("row")?, next_action)
        }
        _ => Err(OpsError::invalid_request("unsupported operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-11-18T12:00:00+00:00";

    fn now() -> Stamp {
        parse_stamp(NOW).unwrap()
    }

    fn minutes_ago(minutes: i64) -> String {
        now()
            .shift_micros(-i128::from(minutes) * 60_000_000)
            .isoformat()
    }

    fn policy() -> Map<String, Value> {
        json!({"stall_minutes": 60, "owner_alert_hours": 6})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn needs_alert_covers_every_verdict_and_streak_boundary() {
        assert!(needs_alert(&json!({"controller": "work-queue", "verdict": "stale"})).unwrap());
        assert!(needs_alert(&json!({"controller": "x", "verdict": "missing"})).unwrap());
        assert!(!needs_alert(&json!({"controller": "x", "verdict": "healthy"})).unwrap());
        assert!(!needs_alert(
            &json!({"controller": "x", "verdict": "degraded", "consecutive_failures": 9})
        )
        .unwrap());
        assert!(!needs_alert(
            &json!({"controller": "x", "verdict": "running", "consecutive_failures": 9})
        )
        .unwrap());
        // work-queue needs six: one below is quiet, six alerts.
        assert!(!needs_alert(
            &json!({"controller": "work-queue", "verdict": "failing", "consecutive_failures": 5})
        )
        .unwrap());
        assert!(needs_alert(
            &json!({"controller": "work-queue", "verdict": "failing", "consecutive_failures": 6})
        )
        .unwrap());
        // Per-controller defaults: work-flow 1, review-coverage 2, otherwise 3.
        assert!(needs_alert(
            &json!({"controller": "work-flow", "verdict": "failing", "consecutive_failures": 1})
        )
        .unwrap());
        assert!(!needs_alert(
            &json!({"controller": "review-coverage", "verdict": "failing", "consecutive_failures": 1})
        )
        .unwrap());
        assert!(needs_alert(
            &json!({"controller": "review-coverage", "verdict": "failing", "consecutive_failures": 2})
        )
        .unwrap());
        assert!(!needs_alert(
            &json!({"controller": "review-sentinel", "verdict": "failing", "consecutive_failures": 2})
        )
        .unwrap());
        // A missing count is zero, and a failing row without a controller raises.
        assert!(
            !needs_alert(&json!({"controller": "review-sentinel", "verdict": "failing"})).unwrap()
        );
        assert!(needs_alert(&json!({"verdict": "failing", "consecutive_failures": 9})).is_err());
    }

    #[test]
    fn outage_key_uses_the_python_string_of_the_last_tick() {
        assert_eq!(
            outage_key(
                &json!({"controller": "work-flow", "last_tick": "2026-11-18T12:00:00+00:00"})
            ),
            "work-flow:2026-11-18T12:00:00+00:00"
        );
        assert_eq!(
            outage_key(&json!({"controller": "work-flow"})),
            "work-flow:None"
        );
    }

    // The `ledger_rows()` shape: the raw row plus its parsed `_at`.
    fn ledger(started_minutes_ago: &[i64]) -> Vec<Value> {
        started_minutes_ago
            .iter()
            .map(|minutes| {
                json!({
                    "_at": minutes_ago(*minutes),
                    "started_at": minutes_ago(*minutes),
                    "todo_started": true,
                })
            })
            .collect()
    }

    #[test]
    fn flow_row_without_ledger_is_healthy() {
        let row = flow_row(now(), &policy(), &[], None).unwrap();
        assert_eq!(row["controller"], json!(FLOW));
        assert_eq!(row["verdict"], json!("healthy"));
        assert_eq!(row["consecutive_failures"], json!(0));
        assert_eq!(row["last_tick"], Value::Null);
    }

    #[test]
    fn flow_row_bands_follow_owner_alert_hours() {
        // Below stall_minutes (60): healthy.
        let healthy = flow_row(now(), &policy(), &ledger(&[30]), None).unwrap();
        assert_eq!(healthy["verdict"], json!("healthy"));
        assert_eq!(healthy["consecutive_failures"], json!(0));
        assert_eq!(healthy["last_tick"], json!(minutes_ago(30)));

        // Stalled but below owner_alert_hours (6h): degraded, the repair still works.
        let degraded = flow_row(now(), &policy(), &ledger(&[180]), None).unwrap();
        assert_eq!(degraded["verdict"], json!("degraded"));
        assert_eq!(degraded["consecutive_failures"], json!(3));

        // At owner_alert_hours: failing.
        let failing = flow_row(now(), &policy(), &ledger(&[420]), None).unwrap();
        assert_eq!(failing["verdict"], json!("failing"));
        assert_eq!(failing["consecutive_failures"], json!(7));
        assert_eq!(
            failing["last_failure"]["reason"],
            json!("420 分間 todo 起動も fanout dispatch も、作業中の agent もない")
        );
    }

    #[test]
    fn flow_row_uses_a_fanout_dispatch_as_work() {
        let dispatch = [json!({
            "_at": minutes_ago(30),
            "started_at": minutes_ago(30),
            "parallel_work": {"dispatched": true},
        })];
        let row = flow_row(now(), &policy(), &dispatch, None).unwrap();
        assert_eq!(row["verdict"], json!("healthy"));
        assert_eq!(row["consecutive_failures"], json!(0));
    }

    #[test]
    fn native_seen_only_shortens_the_stall() {
        let stall = ledger(&[540]);
        // Older than the ledger's own start: it would extend the stall, so ignored.
        let older = flow_row(now(), &policy(), &stall, parse_stamp(&minutes_ago(720))).unwrap();
        assert_eq!(older["verdict"], json!("failing"));
        assert_eq!(older["consecutive_failures"], json!(9));
        assert_eq!(older["last_tick"], json!(minutes_ago(540)));

        // Newer and inside the stall window: healthy, and its time is the new tick time.
        let newer = flow_row(now(), &policy(), &stall, parse_stamp(&minutes_ago(30))).unwrap();
        assert_eq!(newer["verdict"], json!("healthy"));
        assert_eq!(newer["consecutive_failures"], json!(0));
        assert_eq!(newer["last_tick"], json!(minutes_ago(30)));

        // Newer but still stalled: the failing band collapses to degraded.
        let degraded = flow_row(now(), &policy(), &stall, parse_stamp(&minutes_ago(120))).unwrap();
        assert_eq!(degraded["verdict"], json!("degraded"));
        assert_eq!(degraded["consecutive_failures"], json!(2));
        assert_eq!(degraded["last_tick"], json!(minutes_ago(120)));
    }

    #[test]
    fn native_seen_is_ignored_when_the_ledger_is_not_stalled() {
        let row = flow_row(
            now(),
            &policy(),
            &ledger(&[30]),
            parse_stamp(&minutes_ago(1200)),
        )
        .unwrap();
        assert_eq!(row["verdict"], json!("healthy"));
        assert_eq!(row["last_tick"], json!(minutes_ago(30)));
    }

    #[test]
    fn coverage_row_degrades_on_missing_unparsable_and_stale_audits() {
        let degraded =
            json!({"controller": COVERAGE, "verdict": "degraded", "consecutive_failures": 0});
        assert_eq!(coverage_row(now(), None).unwrap(), degraded);
        assert_eq!(
            coverage_row(now(), Some(&json!({"checked_at": "yesterday"}))).unwrap(),
            degraded
        );
        assert_eq!(
            coverage_row(now(), Some(&json!({"gaps": []}))).unwrap(),
            degraded
        );
        assert_eq!(
            coverage_row(
                now(),
                Some(&json!({"checked_at": minutes_ago(240), "gaps": []}))
            )
            .unwrap(),
            degraded
        );
    }

    #[test]
    fn coverage_row_bands_on_gaps_and_reads_the_streak() {
        let healthy = coverage_row(
            now(),
            Some(&json!({"checked_at": minutes_ago(60), "gaps": [], "streak": 4})),
        )
        .unwrap();
        assert_eq!(healthy["verdict"], json!("healthy"));
        assert_eq!(healthy["consecutive_failures"], json!(4));
        assert_eq!(healthy["last_tick"], json!(minutes_ago(60)));

        let failing = coverage_row(
            now(),
            Some(&json!({"checked_at": minutes_ago(60), "gaps": [{"kind": "merge_stalled"}]})),
        )
        .unwrap();
        assert_eq!(failing["verdict"], json!("failing"));
        assert_eq!(failing["consecutive_failures"], json!(0));
        assert_eq!(failing["gaps"], json!([{"kind": "merge_stalled"}]));
    }

    #[test]
    fn describe_gap_covers_every_shape() {
        assert_eq!(
            describe_gap(
                &json!({"kind": "pr_outside_review", "key": "DOT-1", "pr": 12, "reason": "draft"})
            )
            .unwrap(),
            "DOT-1: 12 が review 対象外（draft）"
        );
        assert_eq!(
            describe_gap(
                &json!({"kind": "merge_stalled", "repo": "o/r", "open": 3, "last_merge": null})
            )
            .unwrap(),
            "o/r: open PR 3 本、最後の merge なし"
        );
        assert_eq!(
            describe_gap(
                &json!({"kind": "conflict_pileup", "repo": "o/r", "conflicting": ["a", "b"]})
            )
            .unwrap(),
            "o/r: conflict 中の PR 2 本 ['a', 'b']"
        );
        assert_eq!(
            describe_gap(&json!({"kind": "other"})).unwrap(),
            "{\"kind\": \"other\"}"
        );
    }

    fn coverage_row_value() -> Value {
        json!({
            "controller": COVERAGE,
            "verdict": "healthy",
            "consecutive_failures": 2,
            "last_tick": "2026-11-18T11:00:00+00:00",
            "gaps": [{"kind": "merge_stalled", "repo": "o/r", "open": 2,
                      "last_merge": "2026-11-18T10:00:00+00:00"}],
        })
    }

    #[test]
    fn card_text_has_three_shapes() {
        let coverage = card_text(&coverage_row_value(), "").unwrap();
        assert_eq!(
            coverage[0],
            json!("【要確認】review されない PR・merge 停滞が 1 件あります")
        );
        assert!(coverage[1].as_str().unwrap().starts_with(
            "tick は healthy だが、PR の review・merge が進まない状態が 2 回続いている。"
        ));
        assert!(coverage[2].as_str().unwrap().contains(COVERAGE_NEXT_ACTION));

        let flow = card_text(
            &json!({
                "controller": FLOW, "verdict": "failing", "consecutive_failures": 7,
                "last_tick": "2026-11-18T05:00:00+00:00",
                "last_failure": {"reason": "-"},
            }),
            "",
        )
        .unwrap();
        assert_eq!(flow[0], json!("【要確認】AI 作業が 7 時間起動していません"));
        assert!(flow[2].as_str().unwrap().contains(FLOW_NEXT_ACTION));

        // A tick card builds a Python-shaped indent block over sorted keys.
        let row_sorted = json!({
            "consecutive_failures": 6,
            "controller": "work-queue",
            "last_failure": {"reason": "boom"},
            "last_tick": "2026-11-18T11:50:00+00:00",
            "verdict": "failing",
        });
        let tick = card_text(&row_sorted, "fix it").unwrap();
        assert_eq!(
            tick[0],
            json!("【要確認】work-queue tick が止まっています（failing）")
        );
        let body = tick[2].as_str().unwrap();
        assert!(body.contains(TICK_REPAIR));
        assert!(body.contains("\n\n```json\n{\n  \"consecutive_failures\": 6,\n"));
        assert_eq!(
            tick[1],
            json!(
                "work-queue tick が failing です（連続失敗 6 回、最終 tick 2026-11-18T11:50:00+00:00）。理由: boom。todo の起動と work-queue fanout が止まります（review と backlog 昇格は別 tick が続けます）。 制御側の内部作業で、AI が自分で直す。"
            )
        );
    }

    #[test]
    fn card_text_truncates_the_reason_and_the_embedded_row() {
        let long_reason = "失".repeat(200);
        let tick = card_text(
            &json!({"controller": "backlog-promoter", "verdict": "stale",
                    "last_failure": {"reason": long_reason}}),
            "",
        )
        .unwrap();
        let action = tick[1].as_str().unwrap();
        assert!(action.contains(&"失".repeat(160)));
        assert!(!action.contains(&"失".repeat(161)));
        assert!(!action.contains(DEFAULT_IMPACT));
        assert!(action.contains("backlog から todo への昇格が止まります"));

        // An unnamed controller falls back to DEFAULT_IMPACT and no last_tick.
        let unknown = card_text(&json!({"controller": "other", "verdict": "missing"}), "").unwrap();
        assert!(unknown[1].as_str().unwrap().contains(DEFAULT_IMPACT));
        assert!(unknown[1].as_str().unwrap().contains("最終 tick なし"));
        assert!(unknown[1].as_str().unwrap().contains("理由: -。"));
    }

    #[test]
    fn python_dumps_matches_the_python_spelling() {
        assert_eq!(
            python_dumps(&json!({"b": [1, 2], "a": {"c": null}})),
            "{\"a\": {\"c\": null}, \"b\": [1, 2]}"
        );
        assert_eq!(
            python_dumps_indent2(&json!({"a": [1], "b": {}, "c": "x"})),
            "{\n  \"a\": [\n    1\n  ],\n  \"b\": {},\n  \"c\": \"x\"\n}"
        );
        assert_eq!(
            py_repr(&json!({"k": ["a", true, null, 2.5]})),
            "{'k': ['a', True, None, 2.5]}"
        );
    }

    #[test]
    fn handle_rejects_invalid_requests() {
        assert!(handle(json!({"operation": "unknown"})).is_err());
        assert!(handle(json!({"operation": "needs_alert"})).is_err());
        assert!(handle(json!({"operation": "flow_row", "policy": {}, "ledger_rows": []})).is_err());
        assert!(handle(
            json!({"operation": "flow_row", "policy": [], "ledger_rows": [], "now": NOW})
        )
        .is_err());
        assert!(handle(
            json!({"operation": "flow_row", "policy": {"stall_minutes": "soon"},
                              "ledger_rows": [], "now": NOW})
        )
        .is_err());
        assert!(handle(json!({"operation": "coverage_row", "now": NOW,
                              "audit": {"checked_at": NOW, "streak": "lots"}}))
        .is_err());
    }
}
