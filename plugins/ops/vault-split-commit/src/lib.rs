//! Pure port of the `vault-split-commit.py` entry-point shell and the vault
//! persist hook.
//!
//! The wrapper supplies argv, the steward result and the stale-audit payload as
//! JSON. This crate interprets argv, projects the `run_steward(...)` call,
//! maps exit codes and renders console text; it never runs Git, reads or writes
//! files, pushes, or calls Multica, and Python stays authoritative.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// The message Python writes to stderr and exits 2 with when no mode flag is set.
pub const MISSING_MODE_MESSAGE: &str = "Specify --dry-run, --apply, or --audit-stale";

/// argv after the program name, interpreted the way `parse_args()` does.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// `--root` value before `strip()`; empty when absent.
    pub root: String,
    /// `--dry-run` flag.
    pub dry_run: bool,
    /// `--apply` flag.
    pub apply: bool,
    /// `--push` flag.
    pub push: bool,
    /// `--push-now` flag.
    pub push_now: bool,
    /// `--trigger` value; empty when absent.
    pub trigger: String,
    /// `--path` values in order, duplicates kept; `None` when absent.
    pub paths: Option<Vec<String>>,
    /// `--co-author` value; empty when absent.
    pub co_author: String,
    /// `--no-feedback` flag.
    pub no_feedback: bool,
    /// `--audit-stale` flag.
    pub audit_stale: bool,
    /// `--json` flag.
    pub json: bool,
}

/// Parse argv the way `parse_args()` does for the flags this slice covers.
///
/// `--flag value` and `--flag=value` are both accepted. Unknown arguments and
/// argparse's own usage text stay out of scope, so they are rejected as an
/// invalid request instead of being reproduced.
pub fn parse_args(args: &[String]) -> Result<Invocation, OpsError> {
    let mut invocation = Invocation::default();
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        let (flag, inline) = split_flag(argument);
        index += 1;
        match flag {
            "--root" => invocation.root = value_for(flag, inline, args, &mut index)?,
            "--trigger" => invocation.trigger = value_for(flag, inline, args, &mut index)?,
            "--co-author" => invocation.co_author = value_for(flag, inline, args, &mut index)?,
            "--path" => invocation
                .paths
                .get_or_insert_with(Vec::new)
                .push(value_for(flag, inline, args, &mut index)?),
            "--dry-run" => {
                flag_only(flag, inline)?;
                invocation.dry_run = true;
            }
            "--apply" => {
                flag_only(flag, inline)?;
                invocation.apply = true;
            }
            "--push" => {
                flag_only(flag, inline)?;
                invocation.push = true;
            }
            "--push-now" => {
                flag_only(flag, inline)?;
                invocation.push_now = true;
            }
            "--no-feedback" => {
                flag_only(flag, inline)?;
                invocation.no_feedback = true;
            }
            "--audit-stale" => {
                flag_only(flag, inline)?;
                invocation.audit_stale = true;
            }
            "--json" => {
                flag_only(flag, inline)?;
                invocation.json = true;
            }
            _ => {
                return Err(OpsError::invalid_request(format!(
                    "unrecognized argument: {argument}"
                )));
            }
        }
    }
    Ok(invocation)
}

fn split_flag(argument: &str) -> (&str, Option<&str>) {
    if let Some((flag, value)) = argument.split_once('=') {
        if flag.starts_with("--") {
            return (flag, Some(value));
        }
    }
    (argument, None)
}

fn value_for(
    flag: &str,
    inline: Option<&str>,
    args: &[String],
    index: &mut usize,
) -> Result<String, OpsError> {
    if let Some(value) = inline {
        return Ok(value.to_owned());
    }
    let value = args.get(*index).ok_or_else(|| {
        OpsError::invalid_request(format!("argument {flag}: expected one argument"))
    })?;
    *index += 1;
    Ok(value.clone())
}

fn flag_only(flag: &str, inline: Option<&str>) -> Result<(), OpsError> {
    if inline.is_some() {
        return Err(OpsError::invalid_request(format!(
            "argument {flag}: ignored explicit argument"
        )));
    }
    Ok(())
}

/// Project the `run_steward(...)` call `main()` would make for `args`.
///
/// The missing-mode error is returned as [`OpsError::invalid_request`], which
/// the stdio binary reports with exit 2. `--audit-stale` returns from `main()`
/// before the steward call, so there is nothing to project and the result is
/// `null`; the audit path's own text and status come from
/// [`render_audit_text`] and [`audit_exit_code`].
pub fn plan_invocation(args: &[String]) -> Result<Value, OpsError> {
    let invocation = parse_args(args)?;
    if !invocation.dry_run && !invocation.apply && !invocation.audit_stale {
        return Err(OpsError::invalid_request(MISSING_MODE_MESSAGE));
    }
    if invocation.audit_stale {
        return Ok(Value::Null);
    }
    let root = invocation.root.trim();
    Ok(json!({
        "root": if root.is_empty() { Value::Null } else { json!(root) },
        "dry_run": invocation.dry_run,
        "apply": invocation.apply,
        "push": invocation.push,
        "trigger": invocation.trigger,
        "record_feedback": invocation.apply && !invocation.no_feedback,
        "push_now": invocation.push_now,
        "paths": invocation.paths,
        "co_author": invocation.co_author,
    }))
}

/// The process status `main()` returns for one steward result.
pub fn exit_code(result: &Value) -> u8 {
    if truthy(result.get("error")) {
        return 1;
    }
    let skipped = result
        .get("skipped_reason")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if skipped.starts_with("bucket count") || skipped.starts_with("refusing non-main") {
        1
    } else {
        0
    }
}

/// Render the console output `main()` prints for one steward result.
///
/// The result is `{ "stdout": ..., "stderr": ... }`: Python writes the `error:`
/// line to stderr and every other line to stdout.
pub fn render_text(result: &Value) -> Result<Value, OpsError> {
    let object = require_object(result, "result")?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    let branch = object
        .get("branch")
        .ok_or_else(|| OpsError::invalid_request("result.branch is required"))?;
    stdout.push(format!("branch: {}", python_str(branch)));

    let buckets = optional_list(object.get("buckets"), "result.buckets")?;
    stdout.push(format!("buckets: {}", buckets.len()));
    for bucket in buckets {
        let bucket = require_object(bucket, "each result bucket")?;
        stdout.push(format!(
            "- {} ({} files) -> {}",
            python_str(required(bucket, "id")?),
            python_str(required(bucket, "file_count")?),
            python_str(required(bucket, "message")?),
        ));
    }

    if truthy(object.get("excluded")) {
        let excluded = optional_list(object.get("excluded"), "result.excluded")?;
        let mut texts = Vec::with_capacity(excluded.len());
        for path in excluded {
            let path = path.as_str().ok_or_else(|| {
                OpsError::invalid_request("result.excluded must contain only strings")
            })?;
            texts.push(path.to_owned());
        }
        stdout.push(format!("excluded: {}", texts.join(", ")));
    }

    let commits = optional_list(object.get("commits"), "result.commits")?;
    if !commits.is_empty() {
        stdout.push("commits:".to_owned());
        for commit in commits {
            let commit = require_object(commit, "each result commit")?;
            let sha = match commit.get("sha") {
                Some(sha) if truthy(Some(sha)) => python_str(sha),
                _ => "(dry-run)".to_owned(),
            };
            stdout.push(format!(
                "  {sha} {}",
                python_str(required(commit, "message")?)
            ));
        }
    }

    if truthy(object.get("pushed")) {
        stdout.push(format!(
            "pushed: {}",
            object
                .get("push_target")
                .map_or_else(|| "None".to_owned(), python_str)
        ));
    }
    if truthy(object.get("push_deferred")) {
        stdout.push("push_deferred: true (interval guard; commits local)".to_owned());
    }
    if truthy(object.get("skipped_reason")) {
        stdout.push(format!(
            "skipped: {}",
            object
                .get("skipped_reason")
                .map_or_else(|| "None".to_owned(), python_str)
        ));
    }
    if truthy(object.get("error")) {
        stderr.push(format!(
            "error: {}",
            object
                .get("error")
                .map_or_else(|| "None".to_owned(), python_str)
        ));
    }

    Ok(json!({ "stdout": join_lines(&stdout), "stderr": join_lines(&stderr) }))
}

/// Render the `--audit-stale` console text for one `vault_stale_diff_audit` payload.
pub fn render_audit_text(payload: &Value) -> Result<String, OpsError> {
    let object = require_object(payload, "payload")?;
    let mut lines = Vec::new();
    lines.push(format!("stale={}", python_str(required(object, "stale")?)));
    lines.push(format!(
        "eligible_paths={}",
        python_str(required(object, "eligible_path_count")?)
    ));
    for item in optional_list(object.get("stale_paths"), "payload.stale_paths")? {
        let item = require_object(item, "each stale path")?;
        lines.push(format!(
            "- {} ({}h)",
            python_str(required(item, "path")?),
            python_str(required(item, "age_hours")?),
        ));
    }
    Ok(join_lines(&lines))
}

/// The process status `main()` returns for one `--audit-stale` payload.
pub fn audit_exit_code(payload: &Value) -> Result<u8, OpsError> {
    let object = require_object(payload, "payload")?;
    Ok(u8::from(truthy(object.get("stale"))))
}

/// Project the `run_steward(...)` call `persist_vault_changes()` would make.
///
/// `null` when `applied` is false. Otherwise `apply` is forced true and the
/// hook's defaults fill the fields the caller omits.
pub fn persist_request(request: &Value) -> Result<Value, OpsError> {
    let object = require_object(request, "request")?;
    let applied = object
        .get("applied")
        .ok_or_else(|| OpsError::invalid_request("applied is required"))?;
    if !truthy(Some(applied)) {
        return Ok(Value::Null);
    }
    let root = match object.get("root") {
        Some(value) if truthy(Some(value)) => json!(python_str(value)),
        _ => Value::Null,
    };
    Ok(json!({
        "root": root,
        "dry_run": false,
        "apply": true,
        "push": object.get("push").cloned().unwrap_or(json!(true)),
        "trigger": object.get("trigger").cloned().unwrap_or(json!("script")),
        "record_feedback": object.get("record_feedback").cloned().unwrap_or(json!(true)),
        "push_now": object.get("push_now").cloned().unwrap_or(json!(false)),
        "paths": object.get("paths").cloned().unwrap_or(Value::Null),
        "co_author": "",
    }))
}

/// Handle one stdio JSON request.
///
/// Operations: `plan_invocation` (`args`), `exit_code` (`result`),
/// `render_text` (`result`), `render_audit_text` (`payload`),
/// `audit_exit_code` (`payload`) and `persist_request` (the hook's fields).
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "plan_invocation" => {
            let args = object
                .get("args")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("args must be an array"))?;
            let mut texts = Vec::with_capacity(args.len());
            for argument in args {
                let argument = argument
                    .as_str()
                    .ok_or_else(|| OpsError::invalid_request("args must contain only strings"))?;
                texts.push(argument.to_owned());
            }
            plan_invocation(&texts)
        }
        "exit_code" => {
            let result = required(object, "result")?;
            require_object(result, "result")?;
            Ok(json!(exit_code(result)))
        }
        "render_text" => render_text(required(object, "result")?),
        "render_audit_text" => Ok(json!(render_audit_text(required(object, "payload")?)?)),
        "audit_exit_code" => Ok(json!(audit_exit_code(required(object, "payload")?)?)),
        "persist_request" => persist_request(&Value::Object(object.clone())),
        _ => Err(OpsError::invalid_request(format!(
            "unknown operation: {op}"
        ))),
    }
}

fn required<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Value, OpsError> {
    object
        .get(key)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} is required")))
}

fn require_object<'a>(value: &'a Value, field: &str) -> Result<&'a Map<String, Value>, OpsError> {
    value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))
}

fn optional_list<'a>(value: Option<&'a Value>, field: &str) -> Result<&'a [Value], OpsError> {
    match value {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an array or null"
        ))),
    }
}

fn join_lines(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

/// Python truthiness of a JSON value, including a missing key.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// Python `str()` for the JSON scalars that appear in these messages.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(text) => text.clone(),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                integer.to_string()
            } else if let Some(unsigned) = number.as_u64() {
                unsigned.to_string()
            } else if let Some(float) = number.as_f64() {
                // Rust's `Debug` keeps the `.0` Python's `str()` keeps.
                format!("{float:?}")
            } else {
                number.to_string()
            }
        }
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn every_flag_is_parsed() {
        let invocation = parse_args(&args(&[
            "--root",
            "/synthetic/vault",
            "--dry-run",
            "--apply",
            "--push",
            "--push-now",
            "--trigger",
            "manual",
            "--path",
            "a.md",
            "--path",
            "a.md",
            "--co-author",
            "Example <co@example.test>",
            "--no-feedback",
            "--audit-stale",
            "--json",
        ]))
        .unwrap();
        assert_eq!(invocation.root, "/synthetic/vault");
        assert!(invocation.dry_run && invocation.apply && invocation.push);
        assert!(invocation.push_now && invocation.no_feedback);
        assert!(invocation.audit_stale && invocation.json);
        assert_eq!(invocation.trigger, "manual");
        assert_eq!(invocation.co_author, "Example <co@example.test>");
        assert_eq!(
            invocation.paths,
            Some(vec!["a.md".to_owned(), "a.md".to_owned()])
        );
    }

    #[test]
    fn equals_form_and_last_value_win() {
        let invocation =
            parse_args(&args(&["--root=/one", "--root", "/two", "--path=a.md"])).unwrap();
        assert_eq!(invocation.root, "/two");
        assert_eq!(invocation.paths, Some(vec!["a.md".to_owned()]));
    }

    #[test]
    fn missing_mode_is_the_python_message() {
        let error = plan_invocation(&args(&["--json"])).unwrap_err();
        assert_eq!(error.message, MISSING_MODE_MESSAGE);
        assert_eq!(
            error.to_json(),
            json!({ "error": { "kind": "invalid_request", "message": MISSING_MODE_MESSAGE } })
        );
    }

    #[test]
    fn audit_mode_projects_no_steward_call() {
        assert_eq!(
            plan_invocation(&args(&["--audit-stale"])).unwrap(),
            Value::Null
        );
    }

    #[test]
    fn blank_root_becomes_null() {
        for root in ["", "   "] {
            let projection = plan_invocation(&args(&["--dry-run", "--root", root])).unwrap();
            assert_eq!(projection["root"], Value::Null);
        }
    }

    #[test]
    fn record_feedback_needs_apply() {
        let dry_run = plan_invocation(&args(&["--dry-run"])).unwrap();
        assert_eq!(dry_run["record_feedback"], json!(false));
        let apply = plan_invocation(&args(&["--apply"])).unwrap();
        assert_eq!(apply["record_feedback"], json!(true));
        let quiet = plan_invocation(&args(&["--apply", "--no-feedback"])).unwrap();
        assert_eq!(quiet["record_feedback"], json!(false));
    }

    #[test]
    fn near_miss_skip_reasons_stay_zero() {
        for reason in ["bucket_count differs", "refusing to run on a dev branch"] {
            assert_eq!(exit_code(&json!({ "skipped_reason": reason })), 0);
        }
        for reason in [
            "bucket count 3 exceeds the limit",
            "refusing non-main branch: feature",
        ] {
            assert_eq!(exit_code(&json!({ "skipped_reason": reason })), 1);
        }
        assert_eq!(exit_code(&json!({ "error": "boom" })), 1);
        assert_eq!(exit_code(&json!({ "error": null })), 0);
    }

    #[test]
    fn absent_and_empty_collections_render_the_same() {
        let absent = render_text(&json!({
            "branch": "main",
            "buckets": null,
            "excluded": null,
            "commits": null,
            "pushed": false,
            "error": null,
        }))
        .unwrap();
        let empty = render_text(&json!({
            "branch": "main",
            "buckets": [],
            "excluded": [],
            "commits": [],
            "pushed": false,
            "error": "",
        }))
        .unwrap();
        assert_eq!(absent, empty);
        assert_eq!(absent["stdout"], json!("branch: main\nbuckets: 0\n"));
        assert_eq!(absent["stderr"], json!(""));
    }

    #[test]
    fn error_line_goes_to_stderr() {
        let rendered = render_text(&json!({
            "branch": "main",
            "buckets": [],
            "commits": [],
            "pushed": false,
            "error": "vault root is not a git repository",
        }))
        .unwrap();
        assert_eq!(rendered["stdout"], json!("branch: main\nbuckets: 0\n"));
        assert_eq!(
            rendered["stderr"],
            json!("error: vault root is not a git repository\n")
        );
    }

    #[test]
    fn persist_request_forces_apply_and_defaults() {
        assert_eq!(
            persist_request(&json!({ "applied": false, "root": "/synthetic/vault" })).unwrap(),
            Value::Null
        );
        let projection = persist_request(&json!({ "applied": true })).unwrap();
        assert_eq!(
            projection,
            json!({
                "root": null,
                "dry_run": false,
                "apply": true,
                "push": true,
                "trigger": "script",
                "record_feedback": true,
                "push_now": false,
                "paths": null,
                "co_author": "",
            })
        );
    }

    #[test]
    fn unknown_operation_is_invalid() {
        let error = handle(json!({ "op": "nope" })).unwrap_err();
        assert!(
            error.message.contains("unknown operation"),
            "{}",
            error.message
        );
        assert!(handle(json!({ "args": [] })).is_err());
        assert!(handle(json!([])).is_err());
    }
}
