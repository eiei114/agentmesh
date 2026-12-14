//! Pure ports of the decisions in `vault_steward.py`.
//!
//! `build_result` shapes a caller-supplied result. The other operations are
//! the module's guards: `normalize_repo_path` and `validate_repo_path` vet a
//! vault path before Git sees it, `validate_worktree_scope` vet an agent
//! worktree's `--path` arguments, `push_deferred_reason` decides whether the
//! push interval guard still applies, `list_conflicted_paths` reads the
//! unmerged paths out of porcelain text and `format_integrate_failure` renders
//! the operator-facing integrate message.
//!
//! Every caller supplies what the Python function would have loaded itself:
//! the vault root, the push-state document and the current instant are request
//! fields, and porcelain text replaces the `git` call. Nothing here reads the
//! filesystem, runs Git, writes `vault-push-state.json`, or contacts Multica,
//! so Python stays authoritative and the shadow comparison is a plain JSON
//! comparison.

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::{json, Map, Value};

const REQUIRED_BRANCH: &str = "main";

/// `VAULT_PUSH_GUARD_HOURS`'s default, used when the request omits the guard.
pub const DEFAULT_PUSH_GUARD_HOURS: f64 = 6.0;

/// Prefixes the vault helper refuses to commit, repeated here so this crate
/// needs no dependency on the crate that ports them.
const EXCLUDED_PREFIXES: &[&str] = &[".pi-subagents/", ".pi/tmp/"];

/// Exact paths the vault helper refuses to commit.
const EXCLUDED_EXACT: &[&str] = &[
    "import_dry.json",
    ".multica_import_dry.json",
    "games_out.json",
    "progress.md",
    "running",
    "nul",
];

/// Filename patterns the vault helper refuses to commit.
const EXCLUDED_GLOBS: &[&str] = &[
    ".scratch-*",
    ".env",
    ".env.*",
    "credentials.json",
    "credentials.*.json",
];

/// Directories an agent worktree may never touch.
const WORKTREE_SCOPE_PREFIXES: &[&str] = &[
    ".multica/",
    ".pi/skills/",
    ".opencode/skills/",
    "4_Project/Multica-Agent-Strategy/Data/feedback-events/",
    "4_Project/Multica-Agent-Strategy/Data/review-lessons/",
    "4_Project/Multica-Agent-Strategy/Data/review-guardrail-evidence/",
];

/// Runtime files an agent worktree may never touch.
const WORKTREE_SCOPE_EXACT: &[&str] = &["AGENTS.md", "CLAUDE.md"];

type Record = Map<String, Value>;

/// Precomputed bucket fields, in caller-supplied order.
#[derive(Debug, Deserialize)]
pub struct BucketPlan {
    pub bucket_id: String,
    pub files: Vec<String>,
    pub message: String,
}

/// Inputs to the result shaper. Commit, sanitization and skip records are
/// passed through, including any caller-supplied keys or null values.
#[derive(Debug, Deserialize)]
pub struct Request {
    pub root: String,
    pub branch: String,
    pub plans: Vec<BucketPlan>,
    pub excluded: Vec<String>,
    pub commits: Vec<Record>,
    pub pushed: bool,
    pub push_target: String,
    pub skipped_reason: String,
    pub trigger: String,
    pub dry_run: bool,
    #[serde(default)]
    pub push_deferred: bool,
    #[serde(default)]
    pub error: String,
    pub conflicted_paths: Option<Vec<String>>,
    pub agents_md_sanitize: Option<Record>,
    pub skipped_buckets: Option<Vec<Record>>,
}

/// Shape the result without interpreting the supplied plan or outcome.
pub fn build_result(request: Request) -> Value {
    fn nonempty(text: &str) -> Option<&str> {
        (!text.is_empty()).then_some(text)
    }

    let buckets: Vec<_> = request
        .plans
        .into_iter()
        .map(|plan| {
            json!({
                "id": plan.bucket_id,
                "files": plan.files,
                "file_count": plan.files.len(),
                "message": plan.message,
            })
        })
        .collect();

    let mut result = json!({
        "branch": request.branch,
        "required_branch": REQUIRED_BRANCH,
        "dry_run": request.dry_run,
        "trigger": nonempty(&request.trigger),
        "agents_md_sanitize": request.agents_md_sanitize,
        "buckets": buckets,
        "excluded": request.excluded,
        "commits": request.commits,
        "commit_count": request.commits.len(),
        "skipped_buckets": request.skipped_buckets.unwrap_or_default(),
        "pushed": request.pushed,
        "push_deferred": request.push_deferred,
        "push_target": nonempty(&request.push_target),
        "skipped_reason": nonempty(&request.skipped_reason),
        "error": nonempty(&request.error),
        "vault_root": request.root,
    });
    if let Some(paths) = request.conflicted_paths.filter(|paths| !paths.is_empty()) {
        result["conflicted_paths"] = json!(paths);
    }
    result
}

/// `normalize_repo_path`: backslashes become `/`, and nothing else changes.
#[must_use]
pub fn normalize_repo_path(path: &str) -> String {
    path.replace('\\', "/")
}

/// `validate_repo_path`: reject an unsafe path, then return its posix spelling.
///
/// `root` is the caller's already-decided root: an absolute spelling in the
/// same form the steward hands Python (`/synthetic/vault`), never resolved
/// here. The rules are the ones a Windows steward applies, because that is
/// where the vault lives: a drive-absolute, rooted-with-a-drive or UNC path is
/// `unsafe vault path`, a `..` part is `unsafe vault path`, and a path that
/// would resolve outside `root` — a rooted path, or a drive-relative path on
/// another drive — is `vault path escapes root`.
///
/// # Errors
///
/// The Python `RuntimeError` message as `kind: failed`, unchanged.
pub fn validate_repo_path(root: &str, path: &str) -> Result<String, OpsError> {
    if has_parent_part(path) || is_absolute(path) {
        return Err(OpsError::failed(format!("unsafe vault path: {path}")));
    }
    if escapes_root(root, path) {
        return Err(OpsError::failed(format!("vault path escapes root: {path}")));
    }
    Ok(posix_spelling(path))
}

/// `push_deferred_reason`: the defer message, or `None` when a push may run.
///
/// `state` is the already-read `vault-push-state.json` document and `now` is
/// the caller's instant as ISO-8601 text, so this decision never reads the
/// clock. The guard is checked first: a non-positive guard means no deferral
/// and no need to look at the state at all, exactly as Python orders it. A
/// missing, empty or unparseable `last_push_iso` is no deferral; a naive
/// timestamp is read as UTC.
///
/// # Errors
///
/// A request whose `now` is not ISO-8601, or whose `last_push_iso` is neither
/// text nor null, is rejected: Python raises there instead of deciding.
pub fn push_deferred_reason(
    state: &Record,
    guard_hours: f64,
    now: &str,
) -> Result<Option<String>, OpsError> {
    if guard_hours <= 0.0 {
        return Ok(None);
    }
    let last_push = match state.get("last_push_iso") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.is_empty() => return Ok(None),
        Some(Value::String(text)) => match parse_iso8601(text) {
            Some(instant) => instant,
            None => return Ok(None),
        },
        Some(_) => {
            return Err(OpsError::invalid_request(
                "state.last_push_iso must be ISO-8601 text or null",
            ))
        }
    };
    let now = parse_iso8601(now)
        .ok_or_else(|| OpsError::invalid_request("now must be an ISO-8601 timestamp"))?;
    let age_seconds = now.seconds_since(last_push);
    if age_seconds >= guard_hours * 3600.0 {
        return Ok(None);
    }
    let minutes = if age_seconds <= 0.0 {
        0
    } else {
        (age_seconds / 60.0).floor() as i64
    };
    Ok(Some(format!(
        "push deferred: last push {minutes}m ago within {hours}h guard \
         (VAULT_PUSH_GUARD_HOURS={hours}); commits local only",
        hours = python_g(guard_hours)
    )))
}

/// `validate_worktree_scope`: an agent worktree needs exact, permitted paths.
///
/// An absent or empty scope is refused, and so is any entry the vault helper
/// excludes plus the runtime directories and files above. The first offender
/// in caller order names the error; Python iterates a set, so its own order is
/// unspecified and a case carries one offender to stay deterministic.
///
/// # Errors
///
/// The Python `RuntimeError` message as `kind: failed`, unchanged.
pub fn validate_worktree_scope(scope: Option<&[String]>) -> Result<(), OpsError> {
    let Some(paths) = scope.filter(|paths| !paths.is_empty()) else {
        return Err(OpsError::failed(
            "an agent worktree requires exact --path arguments",
        ));
    };
    for path in paths {
        if is_excluded_path(path)
            || WORKTREE_SCOPE_PREFIXES
                .iter()
                .any(|prefix| path.starts_with(prefix))
            || WORKTREE_SCOPE_EXACT.contains(&path.as_str())
        {
            return Err(OpsError::failed(format!(
                "worktree scope contains a runtime or excluded path: {path}"
            )));
        }
    }
    Ok(())
}

/// `list_conflicted_paths`: the unmerged paths of a `git status --porcelain`.
///
/// Python asks `git diff --name-only --diff-filter=U`; the wrapper asks Git
/// once for status text and this reads the same unmerged entries out of it, in
/// the order Git printed them, so no Git call is needed here.
#[must_use]
pub fn list_conflicted_paths(porcelain_text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in porcelain_text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !is_unmerged_entry(line) || line.len() < 4 || line.as_bytes()[2] != b' ' {
            continue;
        }
        let path = line[3..].trim();
        if !path.is_empty() {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// `format_integrate_failure`: the operator-facing integrate message.
///
/// `conflicted` is the caller's already-read conflict list; Python falls back
/// to asking Git for it, which this port cannot do, so an empty list renders
/// the plain integrate message. Only the first twenty paths are listed.
#[must_use]
pub fn format_integrate_failure(
    detail: &str,
    conflicted: &[String],
    rebase_aborted: bool,
) -> String {
    if conflicted.is_empty() {
        return format!(
            "failed to integrate origin/{REQUIRED_BRANCH} (keep both remote and local): {detail}"
        );
    }
    let joined = conflicted
        .iter()
        .take(20)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if conflicted.len() > 20 {
        format!(" (+{} more)", conflicted.len() - 20)
    } else {
        String::new()
    };
    if rebase_aborted {
        return format!(
            "rebase conflict [{joined}{suffix}]; automatic rebase aborted to avoid leaving the \
             vault blocked. Keep both sides, resolve from a fresh clean state, then re-run \
             vault-split-commit.py --apply --push. Detail: {detail}"
        );
    }
    format!(
        "rebase conflict: merge both sides in [{joined}{suffix}], then git add, git rebase \
         --continue, and re-run vault-split-commit.py --apply --push. Detail: {detail}"
    )
}

/// Handle one request: `op` names the operation, the rest are its arguments.
///
/// A request without `op` is the original result shaper, so the existing
/// `build_result` fixtures keep their shape.
///
/// # Errors
///
/// A request that is not a JSON object, names an unknown `op`, or carries an
/// argument of the wrong type.
pub fn handle_request(input: Value) -> Result<Value, OpsError> {
    let Some(object) = input.as_object() else {
        return Err(OpsError::invalid_request("request must be a JSON object"));
    };
    let op = match object.get("op") {
        None | Some(Value::Null) => "build_result",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return Err(OpsError::invalid_request("op must be a string")),
    };
    match op {
        "build_result" => serde_json::from_value(Value::Object(object.clone()))
            .map(build_result)
            .map_err(|_| OpsError::invalid_request("invalid vault stewardship result inputs")),
        "normalize_repo_path" => Ok(json!(normalize_repo_path(string_argument(object, "path")?))),
        "validate_repo_path" => Ok(json!(validate_repo_path(
            string_argument(object, "root")?,
            string_argument(object, "path")?,
        )?)),
        "push_deferred_reason" => {
            let state = state_argument(object)?;
            let guard_hours = guard_hours_argument(object)?;
            let now = string_argument(object, "now")?;
            Ok(json!(push_deferred_reason(&state, guard_hours, now)?))
        }
        "validate_worktree_scope" => {
            let scope = scope_argument(object)?;
            validate_worktree_scope(scope.as_deref())?;
            Ok(Value::Null)
        }
        "list_conflicted_paths" => Ok(json!(list_conflicted_paths(string_argument(
            object,
            "porcelain_text"
        )?))),
        "format_integrate_failure" => {
            let detail = string_argument(object, "detail")?;
            let conflicted = conflicted_argument(object)?;
            let rebase_aborted = bool_argument(object, "rebase_aborted")?;
            Ok(json!(format_integrate_failure(
                detail,
                &conflicted,
                rebase_aborted
            )))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn string_argument<'a>(object: &'a Record, field: &str) -> Result<&'a str, OpsError> {
    match object.get(field) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(OpsError::invalid_request(format!(
            "{field} must be a string"
        ))),
    }
}

fn state_argument(object: &Record) -> Result<Record, OpsError> {
    match object.get("state") {
        None | Some(Value::Null) => Ok(Record::new()),
        Some(Value::Object(state)) => Ok(state.clone()),
        Some(_) => Err(OpsError::invalid_request(
            "state must be the push-state JSON object",
        )),
    }
}

fn guard_hours_argument(object: &Record) -> Result<f64, OpsError> {
    match object.get("guard_hours") {
        None | Some(Value::Null) => Ok(DEFAULT_PUSH_GUARD_HOURS),
        Some(Value::Number(number)) => number.as_f64().ok_or_else(|| {
            OpsError::invalid_request("guard_hours must be a finite number of hours")
        }),
        Some(_) => Err(OpsError::invalid_request(
            "guard_hours must be a finite number of hours",
        )),
    }
}

fn scope_argument(object: &Record) -> Result<Option<Vec<String>>, OpsError> {
    let Some(value) = object.get("scope") else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => Ok(text.clone()),
                _ => Err(OpsError::invalid_request(
                    "scope must be an array of path strings",
                )),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Err(OpsError::invalid_request(
            "scope must be an array of path strings or null",
        )),
    }
}

fn conflicted_argument(object: &Record) -> Result<Vec<String>, OpsError> {
    let Some(value) = object.get("conflicted") else {
        return Ok(Vec::new());
    };
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => Ok(text.clone()),
                _ => Err(OpsError::invalid_request(
                    "conflicted must be an array of path strings",
                )),
            })
            .collect(),
        _ => Err(OpsError::invalid_request(
            "conflicted must be an array of path strings or null",
        )),
    }
}

fn bool_argument(object: &Record, field: &str) -> Result<bool, OpsError> {
    match object.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be a boolean"
        ))),
    }
}

/// Whether a path carries a `..` part, in either separator spelling.
fn has_parent_part(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part == "..")
}

/// Windows `is_absolute`: a drive-absolute or UNC path.
fn is_absolute(path: &str) -> bool {
    if path.starts_with("//") || path.starts_with(r"\\") {
        return true;
    }
    match drive_of(path) {
        Some(drive) => {
            let rest = &path[drive.len()..];
            rest.starts_with('/') || rest.starts_with('\\')
        }
        None => false,
    }
}

/// The `C:` prefix of a path, if it has one.
fn drive_of(path: &str) -> Option<&str> {
    let mut characters = path.char_indices();
    let (_, letter) = characters.next()?;
    let (colon_at, colon) = characters.next()?;
    (letter.is_ascii_alphabetic() && colon == ':').then(|| &path[..=colon_at])
}

/// Whether a path would resolve outside `root` instead of below it.
fn escapes_root(root: &str, path: &str) -> bool {
    if let Some(drive) = drive_of(path) {
        // `C:notes.md` keeps only the drive, so it resolves from that drive's
        // current directory rather than from the root.
        return drive_of(root) != Some(drive);
    }
    // A rooted path keeps its own root when it is joined to the vault root.
    path.starts_with('/') || path.starts_with('\\')
}

/// `Path(path).as_posix()` for a relative path: one `/`, no `.` parts.
fn posix_spelling(path: &str) -> String {
    let parts: Vec<_> = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// Whether a porcelain line reports an unmerged entry.
fn is_unmerged_entry(line: &str) -> bool {
    let bytes = line.as_bytes();
    let (Some(first), Some(second)) = (bytes.first().copied(), bytes.get(1).copied()) else {
        return false;
    };
    matches!(first, b'U' | b'A' | b'D')
        && matches!(second, b'U' | b'A' | b'D')
        && !matches!((first, second), (b'A', b'D') | (b'D', b'A'))
}

/// Whether a normalized path is excluded from commit planning.
fn is_excluded_path(path: &str) -> bool {
    let normalized = normalize_plan_path(path);
    if EXCLUDED_EXACT.contains(&normalized.as_str()) {
        return true;
    }
    if EXCLUDED_PREFIXES.iter().any(|prefix| {
        let directory = prefix.trim_end_matches('/');
        normalized == directory || normalized.starts_with(prefix)
    }) {
        return true;
    }
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    EXCLUDED_GLOBS.iter().any(|pattern| {
        // The vault is Windows, where `fnmatch.fnmatch` matches these ASCII
        // patterns without case sensitivity.
        glob_matches(&normalized, pattern) || glob_matches(basename, pattern)
    })
}

/// The porcelain line's own normalization: backslashes and one leading `./`.
fn normalize_plan_path(path: &str) -> String {
    let normalized = normalize_repo_path(path);
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_owned()
}

fn glob_matches(value: &str, pattern: &str) -> bool {
    let value: Vec<_> = value.to_lowercase().chars().collect();
    let pattern: Vec<_> = pattern.to_lowercase().chars().collect();
    let (mut value_index, mut pattern_index) = (0, 0);
    let (mut star_pattern, mut star_value) = (None, 0);

    while value_index < value.len() {
        if pattern.get(pattern_index) == Some(&value[value_index])
            || pattern.get(pattern_index) == Some(&'?')
        {
            value_index += 1;
            pattern_index += 1;
        } else if pattern.get(pattern_index) == Some(&'*') {
            star_pattern = Some(pattern_index);
            pattern_index += 1;
            star_value = value_index;
        } else if let Some(star) = star_pattern {
            pattern_index = star + 1;
            star_value += 1;
            value_index = star_value;
        } else {
            return false;
        }
    }
    pattern[pattern_index..]
        .iter()
        .all(|character| *character == '*')
}

/// Python's `format(value, "g")` for the guard-hours spelling.
fn python_g(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let scientific = format!("{value:.5e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("Rust always spells a float in scientific form");
    let exponent: i32 = exponent
        .parse()
        .expect("the exponent of a scientific float is an integer");
    if !(-4..6).contains(&exponent) {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{mantissa}e{sign}{:02}", exponent.abs());
    }
    let decimals = (5 - exponent).max(0) as usize;
    let fixed = format!("{value:.decimals$}");
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        fixed
    }
}

/// An instant as Unix seconds plus a nanosecond remainder, read as UTC when
/// the text carries no offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Instant {
    seconds: i64,
    nanos: u32,
}

impl Instant {
    /// Seconds from `earlier` to `self`, as Python's `total_seconds()`.
    fn seconds_since(self, earlier: Self) -> f64 {
        let seconds = (self.seconds - earlier.seconds) as f64;
        let nanos = f64::from(self.nanos) - f64::from(earlier.nanos);
        seconds + nanos / 1_000_000_000.0
    }
}

/// Parse the ISO-8601 spellings `datetime.fromisoformat` accepts here:
/// `YYYY-MM-DD`, optionally followed by `THH:MM[:SS[.ffffff]]` and an optional
/// `Z`, `+HH:MM`, `+HHMM` or `+HH` offset.
fn parse_iso8601(text: &str) -> Option<Instant> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let year = number(&bytes[0..4])?;
    expect(bytes, 4, b'-')?;
    let month = number(&bytes[5..7])?;
    expect(bytes, 7, b'-')?;
    let day = number(&bytes[8..10])?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }

    let mut index = 10;
    let mut hour = 0;
    let mut minute = 0;
    let mut second = 0;
    let mut nanos = 0_u32;
    if bytes.len() > 10 {
        if !matches!(bytes[10], b'T' | b't' | b' ') {
            return None;
        }
        hour = number(bytes.get(11..13)?)?;
        expect(bytes, 13, b':')?;
        minute = number(bytes.get(14..16)?)?;
        index = 16;
        if bytes.get(index) == Some(&b':') {
            second = number(bytes.get(index + 1..index + 3)?)?;
            index += 3;
            if matches!(bytes.get(index).copied(), Some(b'.' | b',')) {
                index += 1;
                let start = index;
                while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                    index += 1;
                }
                if index == start {
                    return None;
                }
                nanos = fractional_nanos(&bytes[start..index]);
            }
        }
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
    }

    let offset = parse_offset(bytes.get(index..)?)?;
    let days = days_from_civil(year, month, day);
    Some(Instant {
        seconds: days * 86_400 + hour * 3_600 + minute * 60 + second - offset,
        nanos,
    })
}

/// The seconds an offset suffix stands for, or `None` when it is not one.
fn parse_offset(bytes: &[u8]) -> Option<i64> {
    match bytes.first().copied() {
        None => Some(0),
        Some(b'Z' | b'z') if bytes.len() == 1 => Some(0),
        Some(sign @ (b'+' | b'-')) => {
            let rest = &bytes[1..];
            let (hours, minutes, seconds) = match rest.len() {
                2 => (number(rest)?, 0, 0),
                4 => (number(&rest[0..2])?, number(&rest[2..4])?, 0),
                5 if rest[2] == b':' => (number(&rest[0..2])?, number(&rest[3..5])?, 0),
                8 if rest[2] == b':' && rest[5] == b':' => (
                    number(&rest[0..2])?,
                    number(&rest[3..5])?,
                    number(&rest[6..8])?,
                ),
                _ => return None,
            };
            offset_seconds(sign, hours, minutes, seconds)
        }
        _ => None,
    }
}

fn offset_seconds(sign: u8, hours: i64, minutes: i64, seconds: i64) -> Option<i64> {
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    let magnitude = hours * 3_600 + minutes * 60 + seconds;
    Some(if sign == b'-' { -magnitude } else { magnitude })
}

/// The first nine fractional digits, scaled to nanoseconds.
fn fractional_nanos(digits: &[u8]) -> u32 {
    let mut nanos = 0_u32;
    for place in 0..9 {
        nanos *= 10;
        if let Some(digit) = digits.get(place).copied() {
            nanos += u32::from(digit - b'0');
        }
    }
    nanos
}

fn number(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let mut value = 0_i64;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
    }
    Some(value)
}

fn expect(bytes: &[u8], at: usize, expected: u8) -> Option<()> {
    (bytes.get(at) == Some(&expected)).then_some(())
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_from_march = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        _ => 28,
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}
