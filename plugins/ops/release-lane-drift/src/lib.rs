//! Release-lane drift classification and managed-project registry parsing.
//!
//! Port of the deterministic core of the vault's `release-lane-drift.py`: the
//! `## Projects` registry scan (`parse_projects` and its `clean`, `cells`,
//! `extract_github_repo` helpers), `parse_semver`, the `auto-release.yml`
//! trigger summary (`workflow_triggers`, `auto_release_trigger`), the dispatch
//! entrypoint choice (`dispatch_entrypoint`), the `evaluate` state machine with
//! its reason strings, and the pure `build_issue_body` projection with its
//! `DRIFT_STATES` / `PUBLISHABLE_STATES` / `BLOCKED_STATES` sets.
//!
//! Python stays the authority for the release lane. This crate performs no I/O:
//! it does not call npm or the GitHub API, read a workflow, a registry file or a
//! local checkout, dispatch a workflow, create an issue or write the state file.
//! Everything the Python functions read arrives already loaded in the request:
//!
//! | request field | Python source |
//! | --- | --- |
//! | `text` | the `## Projects` section of `Registry/managed-projects.md` |
//! | `workflow` | `read_workflow(repo, "auto-release.yml", token)` |
//! | `workflows` | `read_workflow(repo, <name>, token)` for the entrypoint |
//! | `report` | one collected `RepoReport` (versions and trigger summary) |
//! | `reports` | the collected list given to `build_issue_body` |
//!
//! The `http_json`, GitHub contents API, `npm_latest`, `read_workflow`, workflow
//! dispatch and `save_state` paths stay in the Python wrapper. `evaluate`'s
//! `offline` argument is accepted and ignored, exactly as in Python: only
//! `collect` reads it, and `collect` is not part of this slice.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// The Python lane's `DRIFT_STATES` set.
pub const DRIFT_STATES: [&str; 9] = [
    "ahead_of_npm",
    "missing_tag",
    "stale_tag",
    "invalid_version",
    "npm_ahead",
    "no_release_workflow",
    "push_trigger",
    "not_dispatchable",
    "unpublished_package",
];

/// The Python lane's `PUBLISHABLE_STATES` set.
pub const PUBLISHABLE_STATES: [&str; 3] = ["ahead_of_npm", "missing_tag", "stale_tag"];

/// The Python lane's `BLOCKED_STATES` set.
pub const BLOCKED_STATES: [&str; 5] = [
    "no_release_workflow",
    "push_trigger",
    "not_dispatchable",
    "unpublished_package",
    "invalid_version",
];

/// One row of the managed-project registry (`Project`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `project_key` cell.
    pub key: String,
    /// `multica_project_id` cell.
    pub project_id: String,
    /// `repo/workspace` cell, cleaned.
    pub workspace_path: String,
    /// `status` cell.
    pub status: String,
    /// GitHub `owner/name` extracted from the workspace cell.
    pub repo: Option<String>,
}

/// One collected repository report (`RepoReport`); `evaluate` fills state/reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoReport {
    /// Registry project key.
    pub key: String,
    /// Multica project id.
    pub project_id: String,
    /// GitHub `owner/name`.
    pub repo: String,
    /// npm package name read from `package.json`.
    pub package: String,
    /// Version on `main`.
    pub main_version: Option<String>,
    /// Latest npm `dist-tags.latest`.
    pub npm_version: Option<String>,
    /// Latest GitHub release tag.
    pub release_tag: Option<String>,
    /// Drift state; `unknown` until evaluated.
    pub state: String,
    /// Human-readable reason for the state.
    pub reason: String,
    /// Comma-joined `auto-release.yml` triggers, `missing` or `none`.
    pub auto_release_trigger: String,
    /// Workflow file to dispatch, when the lane can dispatch one.
    pub dispatch_workflow: Option<String>,
    /// Note explaining the dispatch entrypoint choice.
    pub dispatch_note: String,
    /// Collection errors; a non-empty list makes the report unavailable.
    pub errors: Vec<String>,
}

impl RepoReport {
    /// The same JSON document `RepoReport.to_dict()` returns.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "key": self.key,
            "project_id": self.project_id,
            "repo": self.repo,
            "package": self.package,
            "main_version": self.main_version,
            "npm_version": self.npm_version,
            "release_tag": self.release_tag,
            "state": self.state,
            "reason": self.reason,
            "auto_release_trigger": self.auto_release_trigger,
            "dispatch_workflow": self.dispatch_workflow,
            "dispatch_note": self.dispatch_note,
            "errors": self.errors,
        })
    }
}

/// Python's whitespace test for `str.strip()`: Unicode `White_Space` plus the
/// ASCII information separators `U+001C`-`U+001F`.
fn is_python_whitespace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()` with Python's whitespace set.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_python_whitespace)
}

/// `str.lstrip()` with Python's whitespace set.
fn py_lstrip(text: &str) -> &str {
    text.trim_start_matches(is_python_whitespace)
}

/// `str.splitlines()`: `\n`, `\r`, `\r\n`, `\v`, `\f`, `U+001C`-`U+001E`,
/// `U+0085`, `U+2028` and `U+2029` end a line, and no empty last line is added.
fn py_splitlines(text: &str) -> Vec<&str> {
    fn is_boundary(c: char) -> bool {
        matches!(
            c,
            '\n' | '\u{b}'
                | '\u{c}'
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
    while let Some((index, c)) = chars.next() {
        let mut boundary_end = index + c.len_utf8();
        let boundary = if c == '\r' {
            if let Some((next_index, '\n')) = chars.peek() {
                boundary_end = next_index + 1;
                chars.next();
            }
            true
        } else {
            is_boundary(c)
        };
        if boundary {
            lines.push(&text[start..index]);
            start = boundary_end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `parse_semver`: a stable `major.minor.patch`, or `None`.
///
/// Python matches `\d`, which also accepts non-ASCII decimal digits; this port
/// accepts ASCII digits and reports integers above `u64::MAX` as invalid.
#[must_use]
pub fn parse_semver(value: Option<&str>) -> Option<(u64, u64, u64)> {
    let trimmed = py_strip(value?);
    let mut parts = trimmed.split('.');
    let major = semver_part(parts.next()?)?;
    let minor = semver_part(parts.next()?)?;
    let patch = semver_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn semver_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse().ok()
}

/// `clean`: strip the cell and one pair of surrounding backticks.
#[must_use]
pub fn clean(cell: &str) -> String {
    let trimmed = py_strip(cell);
    if trimmed.starts_with('`') && trimmed.ends_with('`') {
        let inner = if trimmed.len() >= 2 {
            &trimmed[1..trimmed.len() - 1]
        } else {
            ""
        };
        return py_strip(inner).to_owned();
    }
    trimmed.to_owned()
}

/// `cells`: split one markdown table line into stripped cells.
#[must_use]
pub fn cells(line: &str) -> Vec<String> {
    py_strip(line)
        .trim_matches('|')
        .split('|')
        .map(|cell| py_strip(cell).to_owned())
        .collect()
}

fn is_repo_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

fn repo_char_run(text: &str) -> usize {
    text.bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        .count()
}

/// `^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$`.
fn is_github_slug(value: &str) -> bool {
    let mut parts = value.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None) => {
            !owner.is_empty()
                && !name.is_empty()
                && owner.chars().all(is_repo_char)
                && name.chars().all(is_repo_char)
        }
        _ => false,
    }
}

/// `(?:\.git)?/?$` after the captured `owner/name`, in Python's lazy order.
fn github_tail_matches(rest: &str) -> bool {
    rest.is_empty() || rest == ".git" || rest == ".git/" || rest == "/"
}

fn match_github_url(value: &str, at: usize) -> Option<String> {
    const NEEDLE: &str = "github.com";

    let rest = &value[at + NEEDLE.len()..];
    let separators = rest
        .bytes()
        .take_while(|byte| matches!(byte, b':' | b'/'))
        .count();
    if separators == 0 {
        return None;
    }
    let owner_start = at + NEEDLE.len() + separators;
    let after = &rest[separators..];
    let owner_len = repo_char_run(after);
    if owner_len == 0 || after.as_bytes().get(owner_len) != Some(&b'/') {
        return None;
    }
    let name_start = owner_len + 1;
    let name_run = repo_char_run(&after[name_start..]);
    for name_len in 1..=name_run {
        let end = name_start + name_len;
        if github_tail_matches(&after[end..]) {
            return Some(value[owner_start..owner_start + end].to_owned());
        }
    }
    None
}

/// `extract_github_repo`: accept an `owner/repo` slug, a GitHub URL or an
/// `owner/repo.git` remote; return `None` for anything else.
#[must_use]
pub fn extract_github_repo(value: &str) -> Option<String> {
    const NEEDLE: &str = "github.com";

    let value = clean(value);
    if is_github_slug(&value) {
        return Some(value);
    }
    let mut from = 0;
    while let Some(found) = value[from..].find(NEEDLE) {
        let at = from + found;
        if let Some(repo) = match_github_url(&value, at) {
            return Some(repo);
        }
        from = at + 1;
    }
    None
}

/// `parse_projects`: read only the `## Projects` section of the registry.
#[must_use]
pub fn parse_projects(text: &str) -> Vec<Project> {
    let mut out = Vec::new();
    let mut section: Option<String> = None;
    let mut header: Option<Vec<String>> = None;
    for line in py_splitlines(text) {
        if let Some(name) = line.strip_prefix("## ") {
            section = Some(py_strip(name).to_owned());
            header = None;
            continue;
        }
        if section.as_deref() != Some("Projects") || !line.starts_with('|') {
            continue;
        }
        let row = cells(line);
        if row
            .iter()
            .all(|cell| cell.chars().all(|c| matches!(c, '-' | ':' | ' ')))
        {
            continue;
        }
        let Some(header) = header.as_ref() else {
            header = Some(row.iter().map(|cell| cell.to_lowercase()).collect());
            continue;
        };
        let record: Vec<(&String, &String)> = header.iter().zip(row.iter()).collect();
        // Python builds `dict(zip(header, row))`, so a repeated column name keeps
        // the last column present in the row, not the first.
        let lookup = |name: &str| {
            record
                .iter()
                .rev()
                .find(|(key, _)| key.as_str() == name)
                .map_or("", |(_, value)| value.as_str())
        };
        let key = clean(lookup("project_key"));
        if key.is_empty() {
            continue;
        }
        let workspace = clean(lookup("repo/workspace"));
        out.push(Project {
            key,
            project_id: clean(lookup("multica_project_id")),
            repo: extract_github_repo(&workspace),
            workspace_path: workspace,
            status: clean(lookup("status")),
        });
    }
    out
}

/// `workflow_triggers`: the two-space trigger keys before `permissions:`.
#[must_use]
pub fn workflow_triggers(raw: &str) -> Vec<String> {
    let head = raw.split("permissions:").next().unwrap_or(raw);
    let mut starts = vec![0];
    starts.extend(head.match_indices('\n').map(|(index, _)| index + 1));
    let mut triggers = std::collections::BTreeSet::new();
    for start in starts {
        let Some(after) = head[start..].strip_prefix("  ") else {
            continue;
        };
        let name_len = after
            .bytes()
            .take_while(|byte| byte.is_ascii_lowercase() || *byte == b'_')
            .count();
        if name_len > 0 && after.as_bytes().get(name_len) == Some(&b':') {
            triggers.insert(after[..name_len].to_owned());
        }
    }
    triggers.into_iter().collect()
}

/// `auto_release_trigger`: the trigger summary, or `missing` / `none`.
#[must_use]
pub fn auto_release_trigger(workflow: Option<&str>) -> String {
    let Some(raw) = workflow else {
        return "missing".to_owned();
    };
    let joined = workflow_triggers(raw).join(",");
    if joined.is_empty() {
        "none".to_owned()
    } else {
        joined
    }
}

fn is_regex_whitespace(c: char) -> bool {
    c.is_whitespace()
}

fn whitespace_run(text: &str) -> usize {
    text.char_indices()
        .take_while(|(_, c)| is_regex_whitespace(*c))
        .map(|(index, c)| index + c.len_utf8())
        .last()
        .unwrap_or(0)
}

/// `workflows:\s*\[\s*"([^"]+)"\s*\]` at the start of `rest`.
fn bracket_request_name(rest: &str) -> Option<String> {
    let after_bracket = py_lstrip(rest).strip_prefix('[')?;
    let after_open_quote = py_lstrip(after_bracket).strip_prefix('"')?;
    let name_len = after_open_quote
        .bytes()
        .take_while(|byte| *byte != b'"')
        .count();
    if name_len == 0 {
        return None;
    }
    let after_name = &after_open_quote[name_len..];
    let after_close_quote = after_name.strip_prefix('"')?;
    py_lstrip(after_close_quote).strip_prefix(']')?;
    Some(after_open_quote[..name_len].to_owned())
}

/// `workflows:\s*\n\s*-\s*"?([^"\n]+)"?` at the start of `rest`.
fn block_request_name(rest: &str) -> Option<String> {
    let whitespace = whitespace_run(rest);
    if !rest[..whitespace].contains('\n') {
        return None;
    }
    let after_dash = rest[whitespace..].strip_prefix('-')?;
    let after_dash_whitespace = py_lstrip(after_dash);
    let body = after_dash_whitespace
        .strip_prefix('"')
        .unwrap_or(after_dash_whitespace);
    let name_len = body
        .bytes()
        .take_while(|byte| *byte != b'"' && *byte != b'\n')
        .count();
    if name_len == 0 {
        return None;
    }
    Some(body[..name_len].to_owned())
}

/// The `workflow_run` request-workflow name the Python gate looks for.
fn workflow_run_request_name(raw: &str) -> Option<String> {
    const NEEDLE: &str = "workflows:";
    let offsets: Vec<usize> = raw.match_indices(NEEDLE).map(|(index, _)| index).collect();
    for at in &offsets {
        if let Some(name) = bracket_request_name(&raw[at + NEEDLE.len()..]) {
            return Some(name);
        }
    }
    for at in &offsets {
        if let Some(name) = block_request_name(&raw[at + NEEDLE.len()..]) {
            return Some(name);
        }
    }
    None
}

/// `re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")`.
fn request_workflow_slug(name: &str) -> String {
    let mut out = String::new();
    let mut separator = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            separator = false;
        } else if !separator {
            out.push('-');
            separator = true;
        }
    }
    out.trim_matches('-').to_owned()
}

/// `dispatch_entrypoint`: the workflow to dispatch and its note.
///
/// `read` stands in for `read_workflow(repo, name, token)`: `None` is the
/// Python `None` for an absent file.
pub fn dispatch_entrypoint<F>(triggers: &str, read: F) -> (Option<String>, String)
where
    F: Fn(&str) -> Option<String>,
{
    let listed = |name: &str| triggers.split(',').any(|trigger| trigger == name);
    if listed("workflow_dispatch") {
        return (Some("auto-release.yml".to_owned()), String::new());
    }
    if !listed("workflow_run") {
        return (
            None,
            "release workflow is not reachable from workflow_dispatch".to_owned(),
        );
    }
    let raw = read("auto-release.yml").unwrap_or_default();
    let Some(request_name) = workflow_run_request_name(&raw) else {
        return (
            None,
            "workflow_run gate without a readable request workflow name".to_owned(),
        );
    };
    let request_name = py_strip(&request_name).to_owned();
    if request_name.is_empty() {
        return (
            None,
            "workflow_run gate without a readable request workflow name".to_owned(),
        );
    }
    let candidate = format!("{}.yml", request_workflow_slug(&request_name));
    let Some(raw_request) = read(&candidate) else {
        return (
            None,
            format!("workflow_run gate names '{request_name}' but {candidate} is absent"),
        );
    };
    let request_triggers = workflow_triggers(&raw_request);
    if !request_triggers
        .iter()
        .any(|trigger| trigger == "workflow_dispatch")
    {
        return (
            None,
            format!(
                "{candidate} is not dispatchable (triggers: {})",
                request_triggers.join(",")
            ),
        );
    }
    (
        Some(candidate.clone()),
        format!("workflow_run gate; dispatch {candidate} instead"),
    )
}

/// Python's `str()` of an optional string: `None` prints as `None`.
fn py_str(value: Option<&str>) -> &str {
    value.unwrap_or("None")
}

/// Python's `x or "none"` for an optional string.
fn py_or_none(value: Option<&str>) -> &str {
    match value {
        Some(text) if !text.is_empty() => text,
        _ => "none",
    }
}

/// Python's `repr()` of an optional string.
fn py_repr(value: Option<&str>) -> String {
    let Some(text) = value else {
        return "None".to_owned();
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `evaluate`: fill state/reason from the collected versions.
///
/// The `offline` argument is accepted and ignored exactly like Python's
/// keyword argument: it is read by `collect`, not by this decision.
#[must_use]
pub fn evaluate(mut report: RepoReport, offline: bool) -> RepoReport {
    let _ = offline;
    if !report.errors.is_empty() {
        report.state = "unavailable".to_owned();
        report.reason = report.errors.join("; ");
        return report;
    }

    let Some(main) = parse_semver(report.main_version.as_deref()) else {
        report.state = "invalid_version".to_owned();
        report.reason = format!(
            "main package.json version is not stable semver: {}",
            py_repr(report.main_version.as_deref())
        );
        return report;
    };

    if report.auto_release_trigger == "missing" || report.auto_release_trigger == "none" {
        report.state = "no_release_workflow".to_owned();
        report.reason = "no auto-release workflow on main; publication needs a workflow added \
                         first, which this lane does not authorize"
            .to_owned();
        return report;
    }
    if report
        .auto_release_trigger
        .split(',')
        .any(|trigger| trigger == "push")
    {
        report.state = "push_trigger".to_owned();
        report.reason = "release workflow still publishes on merge; the push trigger must be \
                         removed by a code change this lane does not own"
            .to_owned();
        return report;
    }
    if report.dispatch_workflow.as_deref().unwrap_or("").is_empty() {
        report.state = "not_dispatchable".to_owned();
        report.reason = if report.dispatch_note.is_empty() {
            "release workflow is not reachable from workflow_dispatch".to_owned()
        } else {
            report.dispatch_note.clone()
        };
        return report;
    }

    let npm = parse_semver(report.npm_version.as_deref());
    let tag_version = report
        .release_tag
        .as_deref()
        .and_then(|tag| parse_semver(Some(tag.strip_prefix('v').unwrap_or(tag))));

    let Some(npm) = npm else {
        report.state = "unpublished_package".to_owned();
        report.reason = "package has never been published; the first publish needs Trusted \
                         Publisher setup and is outside this lane"
            .to_owned();
        return report;
    };

    if main > npm {
        report.state = "ahead_of_npm".to_owned();
        report.reason = if tag_version.is_none_or(|tag| main > tag) {
            format!(
                "main {} is ahead of npm {} and release tag {}",
                py_str(report.main_version.as_deref()),
                py_str(report.npm_version.as_deref()),
                py_or_none(report.release_tag.as_deref())
            )
        } else {
            format!(
                "main {} is ahead of npm {}",
                py_str(report.main_version.as_deref()),
                py_str(report.npm_version.as_deref())
            )
        };
        return report;
    }

    if main < npm {
        report.state = "npm_ahead".to_owned();
        report.reason = format!(
            "npm {} is ahead of main {}; publication happened without a matching main version",
            py_str(report.npm_version.as_deref()),
            py_str(report.main_version.as_deref())
        );
        return report;
    }

    match tag_version {
        None => {
            report.state = "missing_tag".to_owned();
            report.reason = format!(
                "npm {} is published but no release tag matches",
                py_str(report.npm_version.as_deref())
            );
        }
        Some(tag) if tag < main => {
            report.state = "stale_tag".to_owned();
            report.reason = format!(
                "release tag {} lags main {}",
                py_str(report.release_tag.as_deref()),
                py_str(report.main_version.as_deref())
            );
        }
        Some(tag) if tag > main => {
            report.state = "tag_ahead".to_owned();
            report.reason = format!(
                "release tag {} is ahead of main {}",
                py_str(report.release_tag.as_deref()),
                py_str(report.main_version.as_deref())
            );
        }
        Some(_) => {
            report.state = "in_sync".to_owned();
            report.reason = String::new();
        }
    }
    report
}

/// `build_issue_body`: the pure issue-body projection of a report list.
#[must_use]
pub fn build_issue_body(reports: &[RepoReport]) -> String {
    let drift: Vec<&RepoReport> = reports
        .iter()
        .filter(|report| DRIFT_STATES.contains(&report.state.as_str()))
        .collect();
    let ahead: Vec<&RepoReport> = drift
        .iter()
        .copied()
        .filter(|report| PUBLISHABLE_STATES.contains(&report.state.as_str()))
        .collect();
    let blocked: Vec<&RepoReport> = drift
        .iter()
        .copied()
        .filter(|report| BLOCKED_STATES.contains(&report.state.as_str()))
        .collect();
    let mut ahead = ahead;
    ahead.sort_by(|a, b| a.state.cmp(&b.state).then_with(|| a.key.cmp(&b.key)));

    let mut lines: Vec<String> = vec![
        "# Release lane: publish managed OSS version bumps".to_owned(),
        String::new(),
        "Generated by `Scripts/release-lane-drift.py`. This issue is the publication".to_owned(),
        "handoff for repositories whose `main` version is not yet released.".to_owned(),
        String::new(),
        "## Scope".to_owned(),
        String::new(),
        format!("- Repositories scanned: {}", reports.len()),
        format!("- Repositories ready to publish: {}", ahead.len()),
        format!(
            "- Repositories blocked by a workflow gap: {}",
            blocked.len()
        ),
        String::new(),
        "## What to do".to_owned(),
        String::new(),
        "For each repository under **Ready to publish**, in the order listed:".to_owned(),
        String::new(),
        "1. Confirm `main` CI is green and the version bump is intentional.".to_owned(),
        "2. Dispatch the repository release workflow on `main` with the explicit".to_owned(),
        "   authorization input the repository requires (`release_authorized`,".to_owned(),
        "   `confirm_release`, or the equivalent). Never enable a push trigger.".to_owned(),
        "3. Verify the tag, GitHub release, and npm `latest` after the run.".to_owned(),
        "4. Report the observed tag and npm version per repository.".to_owned(),
        String::new(),
        "**Constraints.** Do not edit product code, do not bump versions, do not merge".to_owned(),
        "PRs, do not change repository settings or secrets, and do not publish a version"
            .to_owned(),
        "that has no matching `package.json` bump on `main`. If a repository's release".to_owned(),
        "workflow refuses the version, record the exact refusal and leave it unpublished."
            .to_owned(),
        String::new(),
    ];

    if !ahead.is_empty() {
        lines.push("## Ready to publish".to_owned());
        lines.push(String::new());
        lines.push("| repo | package | main | npm | latest tag | dispatch |".to_owned());
        lines.push("|---|---|---|---|---|---|".to_owned());
        for report in &ahead {
            let workflow = py_str(report.dispatch_workflow.as_deref());
            let dispatch = if report.dispatch_note.is_empty() {
                format!("`{workflow}`")
            } else {
                format!("`{workflow}` ({})", report.dispatch_note)
            };
            lines.push(format!(
                "| {} | `{}` | {} | {} | {} | {dispatch} |",
                report.repo,
                report.package,
                py_str(report.main_version.as_deref()),
                py_or_none(report.npm_version.as_deref()),
                py_or_none(report.release_tag.as_deref())
            ));
        }
        lines.push(String::new());
    }

    if !blocked.is_empty() {
        lines.push("## Blocked by a workflow gap".to_owned());
        lines.push(String::new());
        lines.push(
            "These repositories cannot be published by this lane. Report the gap; do not"
                .to_owned(),
        );
        lines.push("add or modify workflows here.".to_owned());
        lines.push(String::new());
        lines.push("| repo | package | state | main | npm | latest tag | detail |".to_owned());
        lines.push("|---|---|---|---|---|---|---|".to_owned());
        let mut sorted = blocked;
        sorted.sort_by(|a, b| a.key.cmp(&b.key));
        for report in sorted {
            lines.push(format!(
                "| {} | `{}` | {} | {} | {} | {} | {} |",
                report.repo,
                report.package,
                report.state,
                py_or_none(report.main_version.as_deref()),
                py_or_none(report.npm_version.as_deref()),
                py_or_none(report.release_tag.as_deref()),
                report.reason
            ));
        }
        lines.push(String::new());
    }

    let other: Vec<&RepoReport> = drift
        .iter()
        .copied()
        .filter(|report| {
            !PUBLISHABLE_STATES.contains(&report.state.as_str())
                && !BLOCKED_STATES.contains(&report.state.as_str())
        })
        .collect();
    if !other.is_empty() {
        lines.push("## Other release-state drift".to_owned());
        lines.push(String::new());
        lines.push("| repo | package | state | main | npm | latest tag | detail |".to_owned());
        lines.push("|---|---|---|---|---|---|---|".to_owned());
        let mut sorted = other;
        sorted.sort_by(|a, b| a.key.cmp(&b.key));
        for report in sorted {
            lines.push(format!(
                "| {} | `{}` | {} | {} | {} | {} | {} |",
                report.repo,
                report.package,
                report.state,
                py_or_none(report.main_version.as_deref()),
                py_or_none(report.npm_version.as_deref()),
                py_or_none(report.release_tag.as_deref()),
                report.reason
            ));
        }
        lines.push(String::new());
    }

    let in_sync: Vec<&RepoReport> = reports
        .iter()
        .filter(|report| report.state == "in_sync")
        .collect();
    if !in_sync.is_empty() {
        lines.push("## In sync".to_owned());
        lines.push(String::new());
        lines.push(
            in_sync
                .iter()
                .map(|report| {
                    format!(
                        "`{}` {}",
                        report.package,
                        py_str(report.main_version.as_deref())
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        lines.push(String::new());
    }

    let broken: Vec<&RepoReport> = reports
        .iter()
        .filter(|report| report.state == "unavailable")
        .collect();
    if !broken.is_empty() {
        lines.push("## Not evaluated".to_owned());
        lines.push(String::new());
        lines.push("| repo | detail |".to_owned());
        lines.push("|---|---|".to_owned());
        for report in broken {
            lines.push(format!("| {} | {} |", report.repo, report.reason));
        }
        lines.push(String::new());
    }

    lines.push("## Notes".to_owned());
    lines.push(String::new());
    lines.push(
        "- Drift is computed from each repository's `package.json` on its default branch"
            .to_owned(),
    );
    lines.push("  against npm `latest` and the latest GitHub release tag.".to_owned());
    lines.push(
        "- The `dispatch` column names the workflow to run with `gh workflow run` on".to_owned(),
    );
    lines.push("  `main`. A `workflow_run` note means the privileged workflow is only".to_owned());
    lines.push(
        "  reachable through its unprivileged request workflow; dispatch that one.".to_owned(),
    );
    lines.push(
        "- A `push` trigger or a missing workflow is reported, never fixed, by this lane."
            .to_owned(),
    );
    lines.push("- This issue does not authorize code changes. Publication only.".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn sorted_states(states: &[&'static str]) -> Vec<String> {
    let mut sorted: Vec<String> = states.iter().map(|state| (*state).to_owned()).collect();
    sorted.sort();
    sorted
}

/// Handle one request document.
///
/// The request shape is documented in the crate README.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let fields = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let operation = match fields.get("operation") {
        Some(Value::String(operation)) => operation.as_str(),
        None | Some(Value::Null) => {
            return Err(OpsError::invalid_request("operation is required"));
        }
        Some(_) => return Err(OpsError::invalid_request("operation must be a string")),
    };
    match operation {
        "parse_semver" => {
            let value = optional_string(fields.get("value"), "value")?;
            Ok(match parse_semver(value.as_deref()) {
                Some((major, minor, patch)) => json!([major, minor, patch]),
                None => Value::Null,
            })
        }
        "clean" => Ok(Value::String(clean(&required_string(fields, "cell")?))),
        "cells" => Ok(json!(cells(&required_string(fields, "line")?))),
        "extract_github_repo" => Ok(
            match extract_github_repo(&required_string(fields, "value")?) {
                Some(repo) => Value::String(repo),
                None => Value::Null,
            },
        ),
        "parse_projects" => {
            let text = required_string(fields, "text")?;
            Ok(Value::Array(
                parse_projects(&text)
                    .into_iter()
                    .map(|project| {
                        json!({
                            "key": project.key,
                            "project_id": project.project_id,
                            "workspace_path": project.workspace_path,
                            "status": project.status,
                            "repo": project.repo,
                        })
                    })
                    .collect(),
            ))
        }
        "workflow_triggers" => Ok(json!(workflow_triggers(&required_string(fields, "raw")?))),
        "auto_release_trigger" => {
            let workflow = optional_string(fields.get("workflow"), "workflow")?;
            Ok(Value::String(auto_release_trigger(workflow.as_deref())))
        }
        "dispatch_entrypoint" => {
            let triggers = required_string(fields, "triggers")?;
            let workflows = workflow_map(fields.get("workflows"))?;
            let read = |name: &str| {
                workflows
                    .get(name)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            let (workflow, note) = dispatch_entrypoint(&triggers, read);
            Ok(json!({ "workflow": workflow, "note": note }))
        }
        "evaluate" => {
            let report = fields
                .get("report")
                .ok_or_else(|| OpsError::invalid_request("report is required"))?;
            let offline = optional_bool(fields.get("offline"), "offline")?;
            Ok(evaluate(report_from_json(report, "report")?, offline).to_json())
        }
        "build_issue_body" => {
            let reports = fields
                .get("reports")
                .and_then(Value::as_array)
                .ok_or_else(|| OpsError::invalid_request("reports must be an array"))?;
            let reports: Vec<RepoReport> = reports
                .iter()
                .map(|report| report_from_json(report, "reports[]"))
                .collect::<Result<_, _>>()?;
            Ok(Value::String(build_issue_body(&reports)))
        }
        "state_sets" => Ok(json!({
            "drift_states": sorted_states(&DRIFT_STATES),
            "publishable_states": sorted_states(&PUBLISHABLE_STATES),
            "blocked_states": sorted_states(&BLOCKED_STATES),
        })),
        other => Err(OpsError::invalid_request(format!(
            "unknown operation: {other}"
        ))),
    }
}

fn required_string(fields: &Map<String, Value>, field: &str) -> Result<String, OpsError> {
    match fields.get(field) {
        Some(Value::String(text)) => Ok(text.clone()),
        None | Some(Value::Null) => Err(OpsError::invalid_request(format!("{field} is required"))),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a string"
        ))),
    }
}

fn optional_string(value: Option<&Value>, field: &str) -> Result<Option<String>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a string"
        ))),
    }
}

fn optional_bool(value: Option<&Value>, field: &str) -> Result<bool, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a boolean"
        ))),
    }
}

fn workflow_map(value: Option<&Value>) -> Result<Map<String, Value>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => {
            for (name, text) in map {
                if !(text.is_null() || text.is_string()) {
                    return Err(OpsError::invalid_request(format!(
                        "workflows[{name}] must be a string or null"
                    )));
                }
            }
            Ok(map.clone())
        }
        Some(_) => Err(OpsError::invalid_request(
            "workflows must be an object of workflow name to text",
        )),
    }
}

fn field_string(
    fields: &Map<String, Value>,
    name: &str,
    owner: &str,
) -> Result<Option<String>, OpsError> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{owner}.{name} must be a string"
        ))),
    }
}

fn report_from_json(value: &Value, owner: &str) -> Result<RepoReport, OpsError> {
    let fields = value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{owner} must be an object")))?;
    let required = |name: &str| -> Result<String, OpsError> {
        match fields.get(name) {
            Some(Value::String(text)) => Ok(text.clone()),
            _ => Err(OpsError::invalid_request(format!(
                "{owner}.{name} must be a string"
            ))),
        }
    };
    let errors = match fields.get("errors") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    OpsError::invalid_request(format!("{owner}.errors must be strings"))
                })
            })
            .collect::<Result<_, _>>()?,
        Some(_) => {
            return Err(OpsError::invalid_request(format!(
                "{owner}.errors must be an array"
            )))
        }
    };
    Ok(RepoReport {
        key: required("key")?,
        project_id: required("project_id")?,
        repo: required("repo")?,
        package: required("package")?,
        main_version: field_string(fields, "main_version", owner)?,
        npm_version: field_string(fields, "npm_version", owner)?,
        release_tag: field_string(fields, "release_tag", owner)?,
        state: field_string(fields, "state", owner)?.unwrap_or_else(|| "unknown".to_owned()),
        reason: field_string(fields, "reason", owner)?.unwrap_or_default(),
        auto_release_trigger: field_string(fields, "auto_release_trigger", owner)?
            .unwrap_or_default(),
        dispatch_workflow: field_string(fields, "dispatch_workflow", owner)?,
        dispatch_note: field_string(fields, "dispatch_note", owner)?.unwrap_or_default(),
        errors,
    })
}
