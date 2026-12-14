//! Read-only workflow-health smells and review-scope findings, ported from the
//! vault's `4_Project/Multica-Agent-Strategy/Scripts/audit-workflow-health.py`.
//!
//! The ported slice builds findings and writes nothing. No calendar read, no
//! log read, no registry load, no `gh` call, no daemon probe and no Multica call
//! sits in this crate: everything the Python functions read arrives already
//! loaded in the request.
//!
//! | request field | Python source |
//! | --- | --- |
//! | `files` (calendar) | `Data/AI-Execution-Calendar/*.md`, already read |
//! | `files` (logs) | `Progress/*.err`, already read, with each file's `st_mtime` |
//! | `issues` | the `issue list` rows for the open statuses |
//! | `managed_ids` | `{p.multica_project_id for p in projects.values() if p.multica_project_id}` |
//! | `ci` | `github_workflow_exists(repo)`, one boolean per repository |
//!
//! `main()`, `build_findings()`, `daemon_context()`, `runtime_online()`,
//! `merge_daemon_findings()`, `github_workflow_exists()` and the vault
//! stale-diff audit stay with the vault controller. Python remains the
//! authority: this crate reports the same `code`, `severity`, `detail`,
//! `count`, `path` and `next_action` values and never decides to act.
//!
//! Python `str` semantics are reproduced where they are observable:
//! `py_strip`/`py_splitlines` follow `str.strip()`/`str.splitlines()` and the
//! regex `\s`/Falsy rules follow CPython's, because `parse_dataview_fields()`
//! splits note text and `issue_has_project_binding()` tests `or` chains.
//!
//! The ISO-8601 parser is the one this workspace already carries for the same
//! CPython grammar (`plugins/ops/workflow-finding-state-common`): `parse_dt()`
//! normalizes through `astimezone(timezone.utc)` exactly as that parser does,
//! including the process local offset Python applies to a timestamp that
//! carries none.

use std::collections::BTreeMap;

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
pub use agentmesh_ops_workflow_finding_state_common::{parse_event_dt, EventTime};
use serde::Deserialize;
use serde_json::{json, Map, Value};

#[cfg(test)]
mod tests;

/// An `in_review` issue outside every managed project.
pub const UNMANAGED_REVIEW_SCOPE_CODE: &str = "in_review_outside_managed_scope";
/// A repository that already holds an `in_review` PR and has no CI.
pub const MANAGED_REPO_WITHOUT_CI_CODE: &str = "managed_repo_without_ci";
/// A controller could not resolve the assignee name a log line carries.
pub const ASSIGNEE_NAME_RESOLUTION_CODE: &str = "assignee_name_resolution_failed";

/// The statuses `projectless_review_issues()` treats as live work.
pub const LIVE_STATUSES: [&str; 5] = ["todo", "backlog", "in_progress", "in_review", "blocked"];

/// The owner/repository shape `review_scope_findings()` probes for.
pub const GITHUB_REPO_PREFIX: &str = "eiei114/";

/// `next_action` of a resolved-assignee smell.
pub const ASSIGNEE_NEXT_ACTION: &str =
    "controllerはslug/display nameを正規化するか、agent IDでassignする。";

const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_DAY: i128 = 86_400 * MICROS_PER_SECOND;

/// One calendar note, already read (`read_text(encoding="utf-8-sig")`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarFile {
    /// The file name `glob("*.md")` supplied. The summary counts statuses, so
    /// the name itself never reaches a finding.
    pub name: String,
    /// The note text.
    pub text: String,
}

/// One `*.err` progress log, already read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    /// `str(path.relative_to(root))`, the label the finding carries.
    pub path: String,
    /// `datetime.fromtimestamp(stat.st_mtime, tz=timezone.utc)`, or `None`
    /// where the stat failed and Python would skip the file.
    pub mtime: Option<EventTime>,
    /// `read_text(encoding="utf-8-sig", errors="replace")`.
    pub text: String,
}

/// `parse_dt(value)`: an aware `datetime` in UTC, or `None` when Python cannot
/// read the value.
///
/// `parse_dt()` calls `value.replace()` before it parses, so a value that is
/// not a string raises `AttributeError` and is caught by the same `except`,
/// which is why a non-string reads as unreadable rather than as an error.
#[must_use]
pub fn parse_dt(value: &Value) -> Option<EventTime> {
    parse_event_dt(value.as_str())
}

/// `datetime.isoformat()` of an instant `parse_dt()` returned: the UTC wall
/// clock, a fraction only when it is non-zero, and `+00:00`.
#[must_use]
pub fn isoformat_utc(instant: EventTime) -> String {
    let days = instant.micros().div_euclid(MICROS_PER_DAY);
    let in_day = instant.micros().rem_euclid(MICROS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let seconds = in_day / MICROS_PER_SECOND;
    let micros = in_day % MICROS_PER_SECOND;
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{fraction}+00:00",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

/// `parse_dataview_fields(path)`: the `key:: value` lines of one note.
///
/// The regex is `^([A-Za-z0-9_ -]+)::\s*(.*)$`. Python opens the file with
/// `encoding="utf-8-sig"`, so a leading byte-order mark is dropped, and
/// `splitlines()` breaks on every Python line boundary. A later line for the
/// same key wins.
#[must_use]
pub fn parse_dataview_fields(text: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    for line in py_splitlines(strip_bom(text)) {
        if let Some((key, value)) = dataview_field(line) {
            fields.insert(key, Value::String(value));
        }
    }
    fields
}

/// `calendar_summary(root, since)`: how many recent notes carry which status.
///
/// A note whose `scheduled_at` Python can read and that falls before `since` is
/// skipped; a note without a readable `scheduled_at` is counted. An empty
/// `ai_status` or `skip_reason` is falsy and not counted.
#[must_use]
pub fn calendar_summary(since: EventTime, files: &[CalendarFile]) -> Value {
    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut skip_reason_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut recent_files = 0_usize;
    for file in files {
        let fields = parse_dataview_fields(&file.text);
        let scheduled = fields.get("scheduled_at").and_then(parse_dt);
        if scheduled.is_some_and(|scheduled| scheduled < since) {
            continue;
        }
        recent_files += 1;
        if let Some(Value::String(status)) = fields.get("ai_status") {
            if !status.is_empty() {
                *status_counts.entry(status.clone()).or_insert(0) += 1;
            }
        }
        if let Some(Value::String(reason)) = fields.get("skip_reason") {
            if !reason.is_empty() {
                *skip_reason_counts.entry(reason.clone()).or_insert(0) += 1;
            }
        }
    }
    json!({
        "recent_files": recent_files,
        "status_counts": status_counts,
        "skip_reason_counts": skip_reason_counts,
    })
}

/// `collect_log_smells(root, since)`: the assignee-resolution failures a
/// controller printed.
///
/// A file is skipped when its `mtime` is unknown or older than `since`, and
/// reported only when it carries both phrases. `detail` is the text between the
/// quotes after the first `matching "`, or `unknown assignee`.
///
/// Python walks `glob("*.err")`, whose order the filesystem decides, so the
/// port reports files in `path` order.
#[must_use]
pub fn collect_log_smells(since: EventTime, files: &[LogFile]) -> Vec<Value> {
    let mut ordered: Vec<&LogFile> = files.iter().collect();
    ordered.sort_by(|left, right| left.path.cmp(&right.path));
    let mut findings = Vec::new();
    for file in ordered {
        let Some(mtime) = file.mtime else {
            continue;
        };
        if mtime < since {
            continue;
        }
        let text = strip_bom(&file.text);
        if !(text.contains("resolve assignee") && text.contains("no member, agent, or squad found"))
        {
            continue;
        }
        findings.push(json!({
            "code": ASSIGNEE_NAME_RESOLUTION_CODE,
            "severity": "warning",
            "path": file.path,
            "detail": matching_quote(text).unwrap_or_else(|| "unknown assignee".to_owned()),
            "next_action": ASSIGNEE_NEXT_ACTION,
        }));
    }
    findings
}

/// `issue_has_project_binding(issue)`: whether any project shape binds it.
///
/// The nested `project` object, `project_id`, the legacy `projectId` and the
/// `metadata` fallback on `project_id`/`project_key` all count. Python's `or`
/// chain decides the order, so a falsy value falls through to the next shape.
#[must_use]
pub fn issue_has_project_binding(issue: &Map<String, Value>) -> bool {
    let mut project_id =
        truthy_copy(issue.get("project_id")).or_else(|| truthy_copy(issue.get("projectId")));
    if let Some(Value::Object(project)) = issue.get("project") {
        project_id = project_id.or_else(|| truthy_copy(project.get("id")));
    }
    project_id.is_some()
        || py_truthy(&metadata(issue, "project_id", Value::Null))
        || py_truthy(&metadata(issue, "project_key", Value::Null))
}

/// `projectless_review_issues(issues)`: live CodeRabbit review work with no
/// project binding, unchanged and in issue order.
#[must_use]
pub fn projectless_review_issues(issues: &[Map<String, Value>]) -> Vec<Value> {
    issues
        .iter()
        .filter(|issue| {
            LIVE_STATUSES.contains(&issue.get("status").and_then(Value::as_str).unwrap_or(""))
                && py_str_or_empty(issue.get("title").unwrap_or(&Value::Null))
                    .to_lowercase()
                    .contains("coderabbit")
                && !issue_has_project_binding(issue)
        })
        .map(|issue| Value::Object(issue.clone()))
        .collect()
}

/// `review_scope_findings(issues, root, ci_probe=...)`: the two ways an
/// `in_review` PR can be un-mergeable without anyone noticing.
///
/// `managed_ids` replaces the registry load and `ci` replaces the probe: a
/// repository mapped to `false` has no CI, `true` or an unknown result (a
/// missing or `null` entry, as `github_workflow_exists()` reports an unreadable
/// inventory) is not a finding. Only repositories that already hold an
/// `in_review` issue with a `pr_url` are considered, and only the first
/// identifier per unmanaged project is named.
#[must_use]
pub fn review_scope_findings(
    issues: &[Map<String, Value>],
    managed_ids: &[String],
    ci: &BTreeMap<String, Option<bool>>,
) -> Vec<Value> {
    let review: Vec<&Map<String, Value>> = issues
        .iter()
        .filter(|issue| issue.get("status").and_then(Value::as_str) == Some("in_review"))
        .collect();

    let mut outside: BTreeMap<String, String> = BTreeMap::new();
    for issue in &review {
        let project_id = py_str_or_empty(issue.get("project_id").unwrap_or(&Value::Null));
        if project_id.is_empty() || managed_ids.contains(&project_id) {
            continue;
        }
        if py_str_or_empty(&metadata(issue, "work_owner", Value::Null)) == "human" {
            continue;
        }
        let identifier = [issue.get("identifier"), issue.get("id")]
            .into_iter()
            .flatten()
            .find(|value| py_truthy(value))
            .map_or_else(String::new, py_str_or_empty);
        outside.entry(project_id).or_insert(identifier);
    }

    let mut findings = Vec::new();
    if !outside.is_empty() {
        let mut detail: Vec<String> = outside
            .iter()
            .map(|(project_id, identifier)| format!("{project_id} <- {identifier}"))
            .collect();
        detail.sort();
        findings.push(json!({
            "code": UNMANAGED_REVIEW_SCOPE_CODE,
            "severity": "warning",
            "detail": detail,
            "count": detail.len(),
            "next_action": "Either register the project in Registry/managed-projects.md with an \
                            allowed status and an /OSS/ workspace, or record it as human-owned. \
                            Until then the delivery lane excludes its PRs silently.",
        }));
    }

    let mut repos: Vec<String> = Vec::new();
    for issue in &review {
        let url = py_str_or_empty(&metadata(issue, "pr_url", Value::Null));
        for repo in github_repo_matches(&url) {
            let repo = repo.to_ascii_lowercase();
            if !repos.contains(&repo) {
                repos.push(repo);
            }
        }
    }
    if repos.is_empty() {
        return findings;
    }
    repos.sort();
    let ci_free: Vec<String> = repos
        .into_iter()
        .filter(|repo| !ci_present(ci, repo))
        .collect();
    if !ci_free.is_empty() {
        findings.push(json!({
            "code": MANAGED_REPO_WITHOUT_CI_CODE,
            "severity": "warning",
            "detail": ci_free,
            "count": ci_free.len(),
            "next_action": "Add a workflow that runs the repository's own suite. The delivery \
                            lane needs one successful non-CodeRabbit check; with no CI every PR \
                            is classified no_checks and opens an unrepairable repair issue.",
        }));
    }
    findings
}

/// Whether the probe says the repository has CI. An unknown result reads as
/// "has CI" so an unreadable inventory is never reported as a defect.
fn ci_present(ci: &BTreeMap<String, Option<bool>>, repo: &str) -> bool {
    ci.get(repo).copied().flatten().unwrap_or(true)
}

/// `re.finditer(r"eiei114/[A-Za-z0-9._-]+", text)`.
fn github_repo_matches(text: &str) -> Vec<String> {
    let mut matches = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(GITHUB_REPO_PREFIX) {
        let begin = from + found;
        let mut end = begin + GITHUB_REPO_PREFIX.len();
        while end < text.len() && is_repo_byte(text.as_bytes()[end]) {
            end += 1;
        }
        if end > begin + GITHUB_REPO_PREFIX.len() {
            matches.push(text[begin..end].to_owned());
            from = end;
        } else {
            // A `/` with no repository name after it is not a match; the search
            // continues one character on, as `re.finditer` does.
            from = begin + 1;
        }
    }
    matches
}

fn is_repo_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

/// `re.search(r'matching "([^"]+)"', text)`: the first quoted name after
/// `matching `, retrying later occurrences when the quotes are empty.
fn matching_quote(text: &str) -> Option<String> {
    const NEEDLE: &str = "matching \"";
    let mut from = 0;
    while let Some(found) = text[from..].find(NEEDLE) {
        let start = from + found + NEEDLE.len();
        let rest = &text[start..];
        if !rest.starts_with('"') {
            if let Some(end) = rest.find('"') {
                return Some(rest[..end].to_owned());
            }
        }
        from += found + 1;
    }
    None
}

/// One `key:: value` line, or `None` when the line is not a dataview field.
fn dataview_field(line: &str) -> Option<(String, String)> {
    let mut end = 0;
    for (index, ch) in line.char_indices() {
        if is_field_name_char(ch) {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let rest = line[end..].strip_prefix("::")?;
    Some((py_strip(&line[..end]).to_owned(), py_strip(rest).to_owned()))
}

/// `[A-Za-z0-9_ -]` from the `parse_dataview_fields()` field-name class.
fn is_field_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | ' ' | '-')
}

/// `str.isspace()`: Unicode `White_Space` plus the four information separators
/// CPython also treats as space.
fn py_is_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

/// `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

/// `bool(value)`.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// A truthy value, cloned; `None` where Python's `or` would fall through.
fn truthy_copy(value: Option<&Value>) -> Option<Value> {
    value.filter(|value| py_truthy(value)).cloned()
}

/// `str(value or "")` for the scalar shapes a project id, identifier or URL
/// can carry. A container keeps its compact JSON spelling, which none of the
/// ported comparisons match either.
fn py_str_or_empty(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => (if *flag { "True" } else { "False" }).to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `text.encode()` read with `encoding="utf-8-sig"`: one leading byte-order
/// mark dropped.
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// `str.splitlines()`: break before each Python line boundary, and drop the
/// empty tail a trailing break would leave.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let Some((offset, ch)) = text[start..]
            .char_indices()
            .find(|(_, ch)| is_line_break(*ch))
        else {
            break;
        };
        let end = start + offset;
        lines.push(&text[start..end]);
        start = end + ch.len_utf8();
        if ch == '\r' && text[start..].starts_with('\n') {
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// The characters `str.splitlines()` breaks on.
fn is_line_break(ch: char) -> bool {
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

/// (year, month, day) for a day count from 1970-01-01.
fn civil_from_days(days: i128) -> (i128, i128, i128) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_position + 2) / 5 + 1;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[derive(Deserialize)]
struct LogFileRequest {
    mtime: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    ParseDt {
        value: Value,
    },
    ParseDataviewFields {
        text: String,
    },
    CalendarSummary {
        since: String,
        #[serde(default)]
        files: BTreeMap<String, String>,
    },
    CollectLogSmells {
        since: String,
        #[serde(default)]
        files: BTreeMap<String, LogFileRequest>,
    },
    IssueHasProjectBinding {
        issue: Map<String, Value>,
    },
    ProjectlessReviewIssues {
        issues: Vec<Map<String, Value>>,
    },
    ReviewScopeFindings {
        issues: Vec<Map<String, Value>>,
        #[serde(default)]
        managed_ids: Vec<String>,
        #[serde(default)]
        ci: BTreeMap<String, Option<bool>>,
    },
}

/// Handle one request document; see `testdata/README.md` for the shapes.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request: Request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid operation or arguments"))?;
    match request {
        Request::ParseDt { value } => Ok(parse_dt(&value)
            .map(|instant| Value::String(isoformat_utc(instant)))
            .unwrap_or(Value::Null)),
        Request::ParseDataviewFields { text } => Ok(Value::Object(parse_dataview_fields(&text))),
        Request::CalendarSummary { since, files } => {
            let files: Vec<CalendarFile> = files
                .into_iter()
                .map(|(name, text)| CalendarFile { name, text })
                .collect();
            Ok(calendar_summary(instant_of(&since)?, &files))
        }
        Request::CollectLogSmells { since, files } => {
            let files: Vec<LogFile> = files
                .into_iter()
                .map(|(path, file)| LogFile {
                    path,
                    // A timestamp the wrapper cannot read is the stat failure
                    // Python skips the file for.
                    mtime: parse_dt(&Value::String(file.mtime)),
                    text: file.text,
                })
                .collect();
            Ok(Value::Array(collect_log_smells(
                instant_of(&since)?,
                &files,
            )))
        }
        Request::IssueHasProjectBinding { issue } => {
            Ok(Value::Bool(issue_has_project_binding(&issue)))
        }
        Request::ProjectlessReviewIssues { issues } => {
            Ok(Value::Array(projectless_review_issues(&issues)))
        }
        Request::ReviewScopeFindings {
            issues,
            managed_ids,
            ci,
        } => Ok(Value::Array(review_scope_findings(
            &issues,
            &managed_ids,
            &ci,
        ))),
    }
}

fn instant_of(text: &str) -> Result<EventTime, OpsError> {
    parse_event_dt(Some(text)).ok_or_else(|| OpsError::invalid_request("since is not ISO-8601"))
}
