//! Read-only stalled work diagnostics ported from `audit-stalled-work.py`.
//!
//! The crate ports the three deterministic helpers that explain an unfinished
//! issue without touching the controller: `latest_run`, `run_output_excerpt`
//! and `infer_root_cause`. It takes synthetic issue and run records plus the
//! finding reason and returns the selected run, the normalized output excerpt
//! and the diagnostic sentence. Status changes, comments, reroutes, Multica
//! calls, git and file access stay in the vault wrapper; the crate has no
//! side effects.
//!
//! Request shape (one JSON object on stdin):
//!
//! ```json
//! {"issue": {...}, "runs": [...], "reason": "todo_has_running_run", "limit": 240}
//! ```
//!
//! `issue` and `runs` are synthetic records. Only `assignee_id` on the issue,
//! and `started_at`, `created_at`, `status`, `error` and `result` (`output`,
//! `stderr`) on a run are read. `limit` is optional and defaults to the Python
//! default of 240; the smallest accepted value is 1, so the Python
//! `combined[:limit - 1]` slice is never negative.
//!
//! Result:
//!
//! ```json
//! {"latest_run": {...}|null, "output_excerpt": "...", "root_cause": "..."}
//! ```
//!
//! `latest_run` is the selected run unchanged, or `null` when `runs` was empty,
//! so a caller can compare findings field by field without rebuilding the run.
//!
//! Known bounds: `str()` of a decoded value covers strings, integers, floats,
//! booleans and null. A non-empty list or object in `output`, `stderr`,
//! `error`, `started_at` or `created_at` is rejected as `invalid_request` with
//! [`UNSUPPORTED_TEXT_MESSAGE`] rather than reproducing Python's container
//! `repr()`, whose key order the crate does not fix; an empty list or object is
//! falsy and becomes an empty string, as in Python. Container values in other
//! run fields are ignored, and `status` is not read: no selection, status
//! change, comment or reroute is made here.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Python's default excerpt limit.
pub const EXCERPT_LIMIT: usize = 240;

/// Message used where a text field holds a value the port does not render.
pub const UNSUPPORTED_TEXT_MESSAGE: &str = "unsupported text value";

/// The ellipsis Python appends when it truncates the excerpt.
pub const ELLIPSIS: char = '…';

type Issue = Map<String, Value>;
type Run = Map<String, Value>;

fn malformed(message: &str) -> OpsError {
    OpsError::invalid_request(message)
}

/// Python truthiness of a decoded JSON value.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python's `a or b` on decoded JSON values.
fn or<'a>(first: &'a Value, second: &'a Value) -> &'a Value {
    if py_truthy(first) {
        first
    } else {
        second
    }
}

/// Python's `str.isspace` for one character.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
fn py_strip(value: &str) -> &str {
    value.trim_matches(py_space)
}

/// Python's shortest `repr()` of a float, whose exponent threshold differs
/// from Rust's: plain digits for exponents in `-4..=15`, otherwise one leading
/// digit and a two-digit signed power.
fn py_float_repr(number: f64) -> String {
    if number.is_nan() {
        return "nan".to_owned();
    }
    if number.is_infinite() {
        return if number > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    // Rust's `{:?}` for f64 is the shortest round-trip form, the same digits
    // Python picks; only the placement of the decimal point differs.
    let text = format!("{number:?}");
    let (sign, magnitude) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.as_str()),
    };
    let (digits, exponent) = match magnitude.split_once('e') {
        Some((mantissa, power)) => (
            mantissa.replace('.', ""),
            power.parse::<i32>().unwrap_or_default(),
        ),
        None => {
            let (integer, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
            if integer == "0" {
                let zeros = fraction.bytes().take_while(|byte| *byte == b'0').count();
                let digits = fraction[zeros..].to_owned();
                (digits, -(i32::try_from(zeros).unwrap_or(i32::MAX)) - 1)
            } else {
                (
                    format!("{integer}{fraction}"),
                    i32::try_from(integer.len()).unwrap_or(i32::MAX) - 1,
                )
            }
        }
    };
    let trimmed = digits.trim_end_matches('0');
    if trimmed.is_empty() {
        return format!("{sign}0.0");
    }
    let digits = trimmed;
    if (-4..16).contains(&exponent) {
        let mut rendered = String::new();
        rendered.push_str(sign);
        if exponent >= 0 {
            let integer_len = usize::try_from(exponent).map_or(usize::MAX, |power| power + 1);
            let split = integer_len.min(digits.len());
            rendered.push_str(&digits[..split]);
            for _ in split..integer_len {
                rendered.push('0');
            }
            rendered.push('.');
            if split < digits.len() {
                rendered.push_str(&digits[split..]);
            } else {
                rendered.push('0');
            }
        } else {
            rendered.push_str("0.");
            for _ in 0..(-exponent - 1) {
                rendered.push('0');
            }
            rendered.push_str(digits);
        }
        return rendered;
    }
    let mut rendered = String::new();
    rendered.push_str(sign);
    rendered.push_str(&digits[..1]);
    if digits.len() > 1 {
        rendered.push('.');
        rendered.push_str(&digits[1..]);
    }
    if exponent < 0 {
        rendered.push_str(&format!("e-{:02}", -exponent));
    } else {
        rendered.push_str(&format!("e+{exponent:02}"));
    }
    rendered
}

/// Python's `str()` of a decoded JSON value.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Null => Ok("None".to_owned()),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Ok(int.to_string())
            } else if let Some(int) = number.as_u64() {
                Ok(int.to_string())
            } else {
                number
                    .as_f64()
                    .map(py_float_repr)
                    .ok_or_else(|| malformed(UNSUPPORTED_TEXT_MESSAGE))
            }
        }
        Value::Array(_) | Value::Object(_) => Err(malformed(UNSUPPORTED_TEXT_MESSAGE)),
    }
}

/// Python's `str(data.get(key) or "")`.
fn text_field(data: &Run, key: &str) -> Result<String, OpsError> {
    let empty = Value::String(String::new());
    let value = or(data.get(key).unwrap_or(&Value::Null), &empty);
    match value {
        Value::String(text) => Ok(text.clone()),
        other => py_str(other),
    }
}

/// Python's `str.splitlines()`: one of the eleven line boundaries ends a line,
/// `\r\n` counts once, an empty string yields no lines and a trailing boundary
/// yields no final empty line.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut previous_was_cr = false;
    for (index, c) in text.char_indices() {
        let boundary = matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if !boundary {
            previous_was_cr = false;
            continue;
        }
        if c == '\n' && previous_was_cr {
            previous_was_cr = false;
            start = index + 1;
            continue;
        }
        lines.push(&text[start..index]);
        previous_was_cr = c == '\r';
        start = index + c.len_utf8();
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Python's `str(run.get("started_at") or run.get("created_at") or "")`.
fn sort_key(run: &Run) -> Result<String, OpsError> {
    let empty = Value::String(String::new());
    let started = or(run.get("started_at").unwrap_or(&Value::Null), &empty);
    let created = or(run.get("created_at").unwrap_or(&Value::Null), &empty);
    match or(started, created) {
        Value::String(text) => Ok(text.clone()),
        other => py_str(other),
    }
}

/// Python's `latest_run`: the run with the greatest
/// `started_at or created_at or ""` text; the first run wins a tie.
pub fn latest_run(runs: &[Value]) -> Result<Option<&Run>, OpsError> {
    let mut selected: Option<(&Run, String)> = None;
    for run in runs {
        let object = run
            .as_object()
            .ok_or_else(|| malformed("runs entries must be JSON objects"))?;
        let key = sort_key(object)?;
        match &selected {
            Some((_, best_key)) if *best_key >= key => {}
            _ => selected = Some((object, key)),
        }
    }
    Ok(selected.map(|(run, _)| run))
}

/// Python's `run_output_excerpt(run, limit=...)`.
pub fn run_output_excerpt(run: Option<&Run>, limit: usize) -> Result<String, OpsError> {
    let empty = Map::new();
    let run = run.unwrap_or(&empty);
    let result = or(run.get("result").unwrap_or(&Value::Null), &Value::Null);
    let Some(result) = result.as_object() else {
        return Ok(String::new());
    };
    let text = text_field(result, "output")?.replace("\r\n", "\n");
    let stderr = text_field(result, "stderr")?.replace("\r\n", "\n");
    let text = py_strip(&text).to_owned();
    let stderr = py_strip(&stderr).to_owned();
    let combined = [text.as_str(), stderr.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if combined.is_empty() {
        return Ok(String::new());
    }
    let normalized = py_splitlines(&combined)
        .into_iter()
        .map(py_strip)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.chars().count() > limit {
        let kept: String = normalized.chars().take(limit - 1).collect();
        return Ok(format!("{kept}{ELLIPSIS}"));
    }
    Ok(normalized)
}

/// Python's `infer_root_cause(issue, run, reason)`. The diagnostic sentences
/// are the controller's own strings, kept verbatim.
pub fn infer_root_cause(
    issue: &Issue,
    run: Option<&Run>,
    reason: &str,
) -> Result<String, OpsError> {
    let output = run_output_excerpt(run, EXCERPT_LIMIT)?;
    let empty = Map::new();
    let error = py_strip(&text_field(run.unwrap_or(&empty), "error")?).to_owned();
    let assignee = issue.get("assignee_id").unwrap_or(&Value::Null);

    let sentence = match reason {
        "in_progress_without_runs" => {
            if py_truthy(assignee) {
                "statusはin_progressだがrun履歴がない。rerun起動またはrun記録の作成が失敗している。"
            } else {
                "statusだけがin_progressへ進み、担当agent割り当てとrun起動が成立していない。Todo Runner/assignee同期の開始失敗。"
            }
        }
        "in_progress_without_assignee" => {
            "in_progressなのに担当agentが空。route metadataはあるがassignee復元が失敗している。"
        }
        "in_progress_latest_run_failed" => {
            if error.is_empty() {
                "latest runがfailed/errorで終了し、後続のblocked/review整理が走っていない。"
            } else {
                return Ok(format!("latest runが失敗した。直接原因: {error}"));
            }
        }
        "in_progress_latest_run_completed_no_status_transition" => {
            if output.contains("Cursor bridge terminated") {
                "Cursor bridgeがexit 1で応答前に落ちた。Multica上はcompleted扱いだが、PR/evidence/handoffが出ていないため実作業は完了していない。"
            } else if output.is_empty() {
                "latest runはcompleted扱いだが、完了成果物もstatus遷移もない。runnerのstatus reconciliation漏れ。"
            } else {
                "latest runはcompleted扱いだが、PR/evidence/handoff/status更新がない。結果出力を人間確認する必要がある。"
            }
        }
        "in_progress_latest_run_cancelled" => {
            "latest runがcancelledで終了したが、todo戻し/blocked/cancelledへの整理が未実行。"
        }
        "todo_has_running_run" => {
            "runは動いているがIssue statusがtodoのまま。Start-to-Progress同期漏れ。"
        }
        "todo_running_run_hung_tool_use" => {
            "runはrunningだが、最後のrun messageがtool_useのままtool_resultへ戻っていない。shell/tool実行がハングした可能性が高い。"
        }
        "todo_has_queued_run" => {
            "Issueはtodoでagent taskはqueuedだが、まだruntimeにclaimされていない。runningではないためStart-to-Progress同期対象ではなく、queue/runtime詰まりとして扱う。"
        }
        "todo_assigned_latest_run_terminal" => {
            "assigned todoのrunが終端済みだが、done/in_review/blocked/todo戻しへの整理が未実行。"
        }
        "todo_assigned_but_idle" => {
            "担当agentは付いているが長時間runが動いていない。agent task起動待ちまたは開始失敗の可能性。"
        }
        _ => "原因未分類。run/status/assigneeの組み合わせを確認する。",
    };
    Ok(sentence.to_owned())
}

fn required<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    request
        .get(key)
        .ok_or_else(|| malformed(&format!("{key} is required")))
}

fn limit_of(request: &Map<String, Value>) -> Result<usize, OpsError> {
    let Some(value) = request.get("limit") else {
        return Ok(EXCERPT_LIMIT);
    };
    let limit = value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .ok_or_else(|| malformed("limit must be an integer of at least 1"))?;
    if limit < 1 {
        return Err(malformed("limit must be an integer of at least 1"));
    }
    Ok(limit)
}

/// Handle one decoded request.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| malformed("request must be a JSON object"))?;
    let issue = required(request, "issue")?
        .as_object()
        .ok_or_else(|| malformed("issue must be a JSON object"))?;
    let runs = required(request, "runs")?
        .as_array()
        .ok_or_else(|| malformed("runs must be an array"))?;
    let reason = required(request, "reason")?
        .as_str()
        .ok_or_else(|| malformed("reason must be a string"))?;
    let limit = limit_of(request)?;

    let run = latest_run(runs)?;
    let output_excerpt = run_output_excerpt(run, limit)?;
    let root_cause = infer_root_cause(issue, run, reason)?;
    Ok(json!({
        "latest_run": run.map_or(Value::Null, |run| Value::Object(run.clone())),
        "output_excerpt": output_excerpt,
        "root_cause": root_cause,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_matches_python() {
        for (value, expected) in [
            (1.0, "1.0"),
            (-0.0, "-0.0"),
            (1.5, "1.5"),
            (1234.5, "1234.5"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1e20, "1e+20"),
            (1e-4, "0.0001"),
            (1e-5, "1e-05"),
            (0.1, "0.1"),
            (f64::NAN, "nan"),
        ] {
            assert_eq!(py_float_repr(value), expected, "{value}");
        }
    }

    #[test]
    fn splitlines_matches_python() {
        for (text, expected) in [
            ("", Vec::<&str>::new()),
            ("\n", vec![""]),
            ("a\n\n", vec!["a", ""]),
            ("a\n", vec!["a"]),
            ("a\r\rb", vec!["a", "", "b"]),
            ("a\r\nb", vec!["a", "b"]),
            ("a\u{1f}b", vec!["a\u{1f}b"]),
            ("a\u{85}b", vec!["a", "b"]),
            ("a\u{2028}\u{2028}b", vec!["a", "", "b"]),
            ("a\u{2029}b", vec!["a", "b"]),
            ("\x0b\x0c", vec!["", ""]),
        ] {
            assert_eq!(py_splitlines(text), expected, "{text:?}");
        }
    }

    #[test]
    fn first_run_wins_a_tie() {
        let runs = [
            json!({"id": "a", "started_at": "2026-01-01T00:00:00Z"}),
            json!({"id": "b", "started_at": "2026-01-01T00:00:00Z"}),
        ];
        assert_eq!(latest_run(&runs).unwrap().unwrap()["id"], "a");
    }

    #[test]
    fn created_at_falls_back_and_empty_is_lowest() {
        let runs = [
            json!({"id": "empty"}),
            json!({"id": "dated", "created_at": "2026-01-02T00:00:00Z"}),
        ];
        assert_eq!(latest_run(&runs).unwrap().unwrap()["id"], "dated");
        let runs = [
            json!({"id": "dated", "created_at": "2026-01-02T00:00:00Z"}),
            json!({"id": "empty"}),
            json!({"id": "older", "started_at": "2025-01-01T00:00:00Z"}),
        ];
        assert_eq!(latest_run(&runs).unwrap().unwrap()["id"], "dated");
        assert_eq!(latest_run(&[]).unwrap(), None);
    }

    #[test]
    fn null_created_at_does_not_beat_a_dated_run() {
        // Python's `x or y or ""` treats an explicit JSON null as falsy, so a
        // run with only `created_at: null` sorts as the empty key.
        let runs = [
            json!({"id": "dated", "started_at": "2025-01-01T00:00:00Z"}),
            json!({"id": "null", "created_at": Value::Null}),
        ];
        assert_eq!(latest_run(&runs).unwrap().unwrap()["id"], "dated");
    }

    #[test]
    fn truncates_at_the_limit_with_an_ellipsis() {
        let run = json!({"result": {"output": "あ".repeat(241)}});
        let excerpt = run_output_excerpt(run.as_object(), EXCERPT_LIMIT).unwrap();
        assert_eq!(excerpt.chars().count(), 240);
        assert!(excerpt.ends_with(ELLIPSIS));
        let exact = json!({"result": {"output": "あ".repeat(240)}});
        assert_eq!(
            run_output_excerpt(exact.as_object(), EXCERPT_LIMIT).unwrap(),
            "あ".repeat(240)
        );
    }

    #[test]
    fn rejects_container_text_and_bad_shapes() {
        assert!(handle(json!([])).is_err());
        assert!(handle(json!({"runs": [], "reason": "x"})).is_err());
        assert!(handle(json!({"issue": {}, "runs": {}, "reason": "x"})).is_err());
        assert!(handle(json!({"issue": {}, "runs": [1], "reason": "x"})).is_err());
        assert!(handle(json!({"issue": {}, "runs": [], "reason": 1})).is_err());
        assert!(handle(json!({"issue": {}, "runs": [], "reason": "x", "limit": 0})).is_err());
        let run = json!({"result": {"output": [1]}});
        assert_eq!(
            run_output_excerpt(run.as_object(), EXCERPT_LIMIT)
                .unwrap_err()
                .message,
            UNSUPPORTED_TEXT_MESSAGE
        );
    }
}
