//! Offline port of `review_work` and the reservation-receipt interpretation in
//! `worker_reserved` from the vault's `run-review-sentinel-tick.py`.
//!
//! The sentinel tick runs the review recipe, then asks one question: which of
//! the delivery report's review exceptions still need an independent reviewer?
//! `review_work` collects the four categories — `needs_review`,
//! `needs_thread_review`, `needs_no_action_review` and
//! `dependencies.needs_review` — and drops empty ones. Before that it asks
//! `worker_reserved` per `needs_review` row whether a native worker already
//! reserved the source, so an in-flight worker is not handed to the reviewer
//! twice.
//!
//! Only the deterministic part is ported: the caller supplies the delivery
//! report and one synthetic reservation receipt (the probe's exit code and its
//! stdout text) per `needs_review` row. Nothing here spawns
//! `work-queue-fanout.py`, calls the Multica CLI, touches git, reads or writes
//! files, triggers an Autopilot or saves gate state.
//!
//! Request shape:
//!
//! ```json
//! {
//!   "delivery": {
//!     "needs_review": [{ "issue": "SYN-1" }],
//!     "needs_thread_review": [],
//!     "needs_no_action_review": [],
//!     "dependencies": { "needs_review": [] }
//!   },
//!   "reservations": [{ "exit": 0, "stdout": "{\"ok\": true, \"reserved\": true}" }]
//! }
//! ```
//!
//! `reservations[i]` is the receipt for the i-th `needs_review` row, in row
//! order. A row with no receipt is an absent probe: it stays in `needs_review`,
//! which is what Python does when the probe cannot answer ("unknown is not a
//! reservation"). Suppression applies to `needs_review` only; the other three
//! categories pass through unchanged.
//!
//! A receipt counts as a reservation only when its exit code is `0` and its
//! stdout decodes to an object with `"ok": true` and `"reserved": true` —
//! JSON booleans, matched like Python's `is True`, so `1` and `"true"` do not
//! count. Stdout is decoded the way `json_output` does: the whole text as
//! JSON, else the last line that starts with `{` and parses.
//!
//! Known bounds (Python raises or silently mangles these; the port reports an
//! `invalid_request` instead): `delivery` must be an object; a category must be
//! absent, falsy or a list; `delivery.dependencies` must be absent, falsy or an
//! object; `reservations` must be absent or a list of objects carrying an
//! integer `exit` and a string `stdout`. Rows are passed through as given.

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};

/// Category keys, in the order Python builds the `work` dict.
const CATEGORIES: [&str; 3] = [
    "needs_review",
    "needs_thread_review",
    "needs_no_action_review",
];
/// Result key for the nested dependency queue.
const DEPENDENCY_KEY: &str = "dependency_needs_review";

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `report.get(field) or []` for a list category.
fn category<'a>(
    owner: &'a Map<String, Value>,
    field: &str,
    path: &str,
) -> Result<&'a [Value], OpsError> {
    let value = owner.get(field).unwrap_or(&Value::Null);
    match value {
        Value::Array(items) => Ok(items.as_slice()),
        _ if !truthy(value) => Ok(&[]),
        _ => Err(invalid(format!("{path}{field} must be a list or empty"))),
    }
}

/// One reservation receipt: the probe's exit code and its stdout text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// Process exit code of the probe.
    pub exit: i64,
    /// Captured stdout of the probe.
    pub stdout: String,
}

/// Python's `str.splitlines()` boundaries.
fn python_lines(text: &str) -> Vec<&str> {
    fn boundary(ch: char) -> bool {
        matches!(
            ch,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        )
    }
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if !boundary(ch) {
            continue;
        }
        let mut next = index + ch.len_utf8();
        if ch == '\r' {
            if let Some((line_feed, '\n')) = chars.peek().copied() {
                chars.next();
                next = line_feed + 1;
            }
        }
        lines.push(&text[start..index]);
        start = next;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `json_output`: the whole text as JSON, else the last line that is a JSON
/// object.
fn json_output(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    for line in python_lines(trimmed).into_iter().rev() {
        let line = line.trim();
        if line.starts_with('{') {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                return Some(value);
            }
        }
    }
    None
}

/// Python's `state.get(key) is True`: only the JSON boolean `true` matches.
fn is_true(state: &Map<String, Value>, key: &str) -> bool {
    matches!(state.get(key), Some(Value::Bool(true)))
}

/// Port of `worker_reserved`'s interpretation of one receipt.
///
/// Unknown is not a reservation: a non-zero exit, unparsable stdout, a
/// non-object document, `ok` that is not `true`, or `reserved` that is not
/// `true` all answer `false`, so the reviewer rechecks the row live.
#[must_use]
pub fn worker_reserved(receipt: &Receipt) -> bool {
    if receipt.exit != 0 {
        return false;
    }
    let Some(state) = json_output(&receipt.stdout) else {
        return false;
    };
    let Some(state) = state.as_object() else {
        return false;
    };
    is_true(state, "ok") && is_true(state, "reserved")
}

/// Read the request's synthetic receipts.
fn receipts(request: &Map<String, Value>) -> Result<Vec<Receipt>, OpsError> {
    let Some(value) = request.get("reservations") else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(invalid("reservations must be a list of receipts"));
    };
    items
        .iter()
        .map(|item| {
            let item = item
                .as_object()
                .ok_or_else(|| invalid("reservation receipts must be objects"))?;
            let exit = item
                .get("exit")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid("a reservation receipt needs an integer exit"))?;
            let stdout = match item.get("stdout").unwrap_or(&Value::Null) {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                _ => return Err(invalid("a reservation receipt stdout must be a string")),
            };
            Ok(Receipt { exit, stdout })
        })
        .collect()
}

/// Port of `review_work`: the four review queues with empty ones dropped.
///
/// `reserved` is only consulted for `needs_review` rows, in row order, matching
/// `[row for row in delivery.get("needs_review") or [] if not reserved(row)]`.
pub fn review_work<F>(delivery: &Map<String, Value>, mut reserved: F) -> Result<Value, OpsError>
where
    F: FnMut(usize, &Value) -> bool,
{
    let mut work = Map::new();
    for field in CATEGORIES {
        let rows = category(delivery, field, "delivery.")?;
        let kept: Vec<Value> = if field == "needs_review" {
            rows.iter()
                .enumerate()
                .filter(|(index, row)| !reserved(*index, row))
                .map(|(_, row)| row.clone())
                .collect()
        } else {
            rows.to_vec()
        };
        if !kept.is_empty() {
            work.insert(field.to_owned(), Value::Array(kept));
        }
    }
    let dependencies = delivery.get("dependencies").unwrap_or(&Value::Null);
    let dependency_rows = match dependencies {
        Value::Object(map) => category(map, "needs_review", "delivery.dependencies.")?,
        _ if !truthy(dependencies) => &[],
        _ => return Err(invalid("delivery.dependencies must be an object or empty")),
    };
    if !dependency_rows.is_empty() {
        work.insert(
            DEPENDENCY_KEY.to_owned(),
            Value::Array(dependency_rows.to_vec()),
        );
    }
    Ok(Value::Object(work))
}

/// Handle one request: apply the synthetic receipts, then summarize the work.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| invalid("request must be an object"))?;
    let delivery = request
        .get("delivery")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("delivery must be an object"))?;
    let receipts = receipts(request)?;
    review_work(delivery, |index, _row| {
        receipts.get(index).is_some_and(worker_reserved)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reserved_receipt() -> Receipt {
        Receipt {
            exit: 0,
            stdout: r#"{"ok": true, "reserved": true}"#.to_owned(),
        }
    }

    #[test]
    fn exact_booleans_are_the_only_reservation() {
        assert!(worker_reserved(&reserved_receipt()));
        for stdout in [
            r#"{"ok": true, "reserved": "true"}"#,
            r#"{"ok": true, "reserved": 1}"#,
            r#"{"ok": true, "reserved": false}"#,
            r#"{"ok": true}"#,
            r#"{"ok": 1, "reserved": true}"#,
            r#"{"ok": "true", "reserved": true}"#,
            r#"{"reserved": true}"#,
        ] {
            assert!(
                !worker_reserved(&Receipt {
                    exit: 0,
                    stdout: stdout.to_owned(),
                }),
                "{stdout}"
            );
        }
    }

    #[test]
    fn failed_absent_and_unparsable_probes_are_not_reservations() {
        let mut failed = reserved_receipt();
        failed.exit = 1;
        assert!(!worker_reserved(&failed));
        assert!(!worker_reserved(&Receipt {
            exit: 0,
            stdout: String::new(),
        }));
        assert!(!worker_reserved(&Receipt {
            exit: 0,
            stdout: "not json".to_owned(),
        }));
        assert!(!worker_reserved(&Receipt {
            exit: 0,
            stdout: "[]".to_owned(),
        }));
    }

    #[test]
    fn stdout_falls_back_to_the_last_json_line() {
        let noisy = Receipt {
            exit: 0,
            stdout: "warning: probe retried\n{\"ok\": false, \"reserved\": true}\n{\"ok\": true, \"reserved\": true}\n"
                .to_owned(),
        };
        assert!(worker_reserved(&noisy));
        // A line that is JSON but does not start with `{` is skipped, so the
        // object after it still decides the answer.
        let array_line = Receipt {
            exit: 0,
            stdout: "log\n[1, 2]\n{\"ok\": true, \"reserved\": true}".to_owned(),
        };
        assert!(worker_reserved(&array_line));
        // A whole-stdout array parses as JSON but is not an object state.
        let non_object = Receipt {
            exit: 0,
            stdout: "[1, 2]".to_owned(),
        };
        assert!(!worker_reserved(&non_object));
    }

    #[test]
    fn suppression_is_scoped_to_needs_review() {
        let delivery = json!({
            "needs_review": [{ "issue": "a" }, { "issue": "b" }],
            "needs_thread_review": [{ "issue": "t" }],
            "needs_no_action_review": [{ "issue": "n" }],
            "dependencies": { "needs_review": [{ "issue": "d" }] }
        });
        let request = json!({
            "delivery": delivery,
            "reservations": [
                { "exit": 0, "stdout": "{\"ok\": true, \"reserved\": true}" },
                { "exit": 0, "stdout": "{\"ok\": true, \"reserved\": false}" }
            ]
        });
        let result = handle(request).expect("valid request");
        assert_eq!(result["needs_review"], json!([{ "issue": "b" }]));
        assert_eq!(result["needs_thread_review"], json!([{ "issue": "t" }]));
        assert_eq!(result["needs_no_action_review"], json!([{ "issue": "n" }]));
        assert_eq!(result["dependency_needs_review"], json!([{ "issue": "d" }]));
    }

    #[test]
    fn empty_categories_are_omitted() {
        let request = json!({
            "delivery": {
                "needs_review": [{ "issue": "a" }],
                "needs_thread_review": [],
                "needs_no_action_review": [],
                "dependencies": { "needs_review": [] }
            },
            "reservations": [{ "exit": 0, "stdout": "{\"ok\": true, \"reserved\": true}" }]
        });
        assert_eq!(handle(request).expect("valid request"), json!({}));
    }

    #[test]
    fn absent_receipts_keep_rows_and_order() {
        let delivery = json!({
            "needs_review": [{ "issue": "a" }, { "issue": "b" }, { "issue": "c" }]
        });
        let result = handle(json!({ "delivery": delivery })).expect("valid request");
        assert_eq!(
            result["needs_review"],
            json!([{ "issue": "a" }, { "issue": "b" }, { "issue": "c" }])
        );
        assert_eq!(result.as_object().expect("object").len(), 1);
    }

    #[test]
    fn malformed_shapes_are_rejected() {
        for request in [
            json!([]),
            json!({}),
            json!({ "delivery": [] }),
            json!({ "delivery": { "needs_review": "row" } }),
            json!({ "delivery": { "needs_review": [] }, "reservations": "receipt" }),
            json!({ "delivery": { "needs_review": [] }, "reservations": [{}] }),
            json!({
                "delivery": { "needs_review": [] },
                "reservations": [{ "exit": 0, "stdout": 1 }]
            }),
            json!({ "delivery": { "dependencies": "lane" } }),
        ] {
            assert!(handle(request.clone()).is_err(), "{request}");
        }
    }
}
