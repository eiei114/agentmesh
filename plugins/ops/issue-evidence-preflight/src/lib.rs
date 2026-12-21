//! Issue evidence preflight reference decisions (unstable).
//!
//! This crate ports the pure decisions of `issue_evidence_preflight_common.py`:
//! which backtick tokens of an issue's `## Evidence` section are repository path
//! references, how metadata and blockers are read, which reason code a stale
//! reference earns and the operator comment that reports it. Python remains
//! authoritative until a separate owner decision switches a controller.
//!
//! The crate is pure. It touches no file system, clock, process, network or
//! Multica CLI. Everything Python learns from `Path.exists`, `rglob`,
//! `read_text` or `fetch_issue_status` arrives in the request instead:
//! the resolved issue text and its `source` label, the project facts, the
//! blocker status map and the `evidence_facts` (`workspace_exists`,
//! `existing_paths`, `orphaned_paths`, `rename_map`).

use std::collections::HashSet;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// `BACKTICK_RE`: one or more non-backtick, non-newline characters between two
/// backticks. [`backtick_tokens`] implements it without a regex dependency.
pub const BACKTICK_PATTERN: &str = r"`([^`\n]+)`";

/// `CODE_SUFFIXES`, in module order.
pub const CODE_SUFFIXES: [&str; 17] = [
    ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".svelte", ".rs", ".py", ".go", ".java", ".kt",
    ".swift", ".json", ".yml", ".yaml", ".toml",
];

/// `PATH_PREFIXES`, in module order.
pub const PATH_PREFIXES: [&str; 9] = [
    "src/",
    "src-tauri/",
    "app/",
    "lib/",
    "tests/",
    "test/",
    "scripts/",
    "crates/",
    "packages/",
];

/// `DONE_LIKE_STATUSES`.
pub const DONE_LIKE_STATUSES: [&str; 5] = ["done", "completed", "cancelled", "canceled", "closed"];

/// `ACCEPTANCE_MARKER`.
pub const ACCEPTANCE_MARKER: &str = "## Acceptance criteria";

/// `IMPLEMENTATION_MARKERS` (used by the wrapper's `file_implements_acceptance`).
pub const IMPLEMENTATION_MARKERS: [&str; 5] = [
    "DiffCard",
    "accept_proposal",
    "reject_proposal",
    "pendingProposal",
    "pending_proposal",
];

/// `REPO_WORKSPACE_REQUIRED_HINTS`, in module order.
pub const REPO_WORKSPACE_REQUIRED_HINTS: [&str; 10] = [
    "github repo metadata",
    "github repository metadata",
    "repository metadata",
    "repo metadata",
    "リポジトリメタデータ",
    "github リポジトリ",
    "npm pack",
    "package.json",
    "changelog.md",
    "security.md",
];

/// The keys of `REPO_WORKSPACE_HINT_PATTERNS`: these hints are regex searches
/// (`npm\s+pack\b`, `package\.json\b`, `changelog\.md\b`, `security\.md\b`);
/// every other hint is a plain substring.
pub const REPO_WORKSPACE_HINT_PATTERNS: [&str; 4] =
    ["npm pack", "package.json", "changelog.md", "security.md"];

/// `PROJECT_PREFIX_RE`; [`project_prefix`] implements it without a regex.
pub const PROJECT_PREFIX_PATTERN: &str = r"^([a-z0-9]+(?:-[a-z0-9]+)+):";

/// `EXTERNAL_TEMPLATE_PREFIXES`.
pub const EXTERNAL_TEMPLATE_PREFIXES: [&str; 2] =
    ["pi-extension-template/", "pi-extension-template@"];

const VAULT_PREFIXES: [&str; 4] = ["4_Project/", "docs/agents/", "docs/adr/", "Assets/"];
const URL_LIKE_PREFIXES: [&str; 4] = ["[[", "http://", "https://", "mention://"];
const STRIP_PUNCTUATION: &str = ".,:;()[]{}";
const STALE_AFTER_BLOCKER_DONE: [&str; 4] = [
    "missing_repo_paths",
    "orphaned_component_reference",
    "renamed_surface",
    "duplicate_already_implemented",
];

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

// ---------------------------------------------------------------------------
// Python string and value helpers
// ---------------------------------------------------------------------------

/// `str.isspace` for one character (Unicode White_Space plus U+001C..U+001F).
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()` with no arguments.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// Python truthiness of a decoded JSON value.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int != 0
            } else if let Some(int) = number.as_u64() {
                int != 0
            } else {
                number.as_f64().is_some_and(|float| float != 0.0)
            }
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `str(value)` for the scalar values the module formats.
///
/// Floats and containers have a Python repr this port does not reproduce, so
/// they are an `invalid_request` instead of a silently different string.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_string()),
        Value::Bool(true) => Ok("True".to_string()),
        Value::Bool(false) => Ok("False".to_string()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(invalid(
            "metadata value is not a string, integer, boolean or null",
        )),
    }
}

/// `parse_metadata_value` (`autopilot_common.py:528-546`).
pub fn parse_metadata_value(value: Value) -> Value {
    let Value::String(raw) = &value else {
        return value;
    };
    let text = py_strip(raw);
    if text.is_empty() {
        return Value::String(String::new());
    }
    if text == "true" {
        return Value::Bool(true);
    }
    if text == "false" {
        return Value::Bool(false);
    }
    if text.starts_with('"') && text.ends_with('"') {
        return serde_json::from_str::<Value>(text).unwrap_or(value);
    }
    if text.starts_with('[') || text.starts_with('{') {
        return serde_json::from_str::<Value>(text).unwrap_or(value);
    }
    value
}

/// `metadata(issue, key, default)`: unwraps an `{"issue": ...}` envelope and
/// reads the parsed metadata map.
fn metadata(issue: &Map<String, Value>, key: &str, default: Value) -> Value {
    let issue = match issue.get("issue") {
        Some(Value::Object(inner)) => inner,
        _ => issue,
    };
    let raw = parse_metadata_value(issue.get("metadata").cloned().unwrap_or(Value::Null));
    match raw {
        Value::Object(map) => parse_metadata_value(map.get(key).cloned().unwrap_or(default)),
        _ => default,
    }
}

/// `as_list` (`autopilot_common.py:594-604`).
fn as_list(value: Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items,
        Value::String(text) => {
            let stripped = py_strip(&text);
            if stripped.is_empty() || stripped == "[]" {
                Vec::new()
            } else {
                vec![Value::String(stripped.to_string())]
            }
        }
        other => vec![other],
    }
}

/// `str(issue.get("title") or "")`.
fn title_text(issue: &Map<String, Value>) -> Result<String, OpsError> {
    match issue.get("title") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(title)) => Ok(title.clone()),
        Some(_) => Err(invalid("issue.title must be a string or null")),
    }
}

// ---------------------------------------------------------------------------
// Text extraction
// ---------------------------------------------------------------------------

/// `strip_frontmatter` (`:85-90`): a leading `---\n` block is dropped only when
/// its `\n---\n` terminator exists.
pub fn strip_frontmatter(text: &str) -> &str {
    if text.starts_with("---\n") {
        if let Some(index) = text.find("\n---\n") {
            return &text[index + "\n---\n".len()..];
        }
    }
    text
}

/// `extract_section` (`:93-102`): from `marker` to the next `\n## `.
pub fn extract_section(text: &str, marker: &str) -> String {
    let body = strip_frontmatter(text);
    let Some(index) = body.find(marker) else {
        return String::new();
    };
    let rest = &body[index + marker.len()..];
    match rest.find("\n## ") {
        Some(next) => rest[..next].to_string(),
        None => rest.to_string(),
    }
}

/// `extract_evidence_section` (`:105-107`): the whole body when `## Evidence`
/// is missing or empty.
pub fn extract_evidence_section(text: &str) -> String {
    let section = extract_section(text, "## Evidence");
    if section.is_empty() {
        strip_frontmatter(text).to_string()
    } else {
        section
    }
}

/// `extract_acceptance_section` (`:124-125`).
pub fn extract_acceptance_section(text: &str) -> String {
    extract_section(text, ACCEPTANCE_MARKER)
}

/// `BACKTICK_RE.findall`: non-overlapping `` `[^`\n]+` `` matches, left to right.
pub fn backtick_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '`' {
            let mut end = index + 1;
            while end < chars.len() && chars[end] != '`' && chars[end] != '\n' {
                end += 1;
            }
            if end > index + 1 && end < chars.len() && chars[end] == '`' {
                tokens.push(chars[index + 1..end].iter().collect());
                index = end + 1;
                continue;
            }
        }
        index += 1;
    }
    tokens
}

/// `normalize_backtick_path_token` (`:192-196`).
pub fn normalize_backtick_path_token(token: &str) -> String {
    py_strip(token)
        .trim_end_matches(|c| STRIP_PUNCTUATION.contains(c))
        .replace('\\', "/")
}

/// `Path(value).suffix` for an already `/`-separated value.
fn path_suffix(value: &str) -> &str {
    let name = value
        .split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or("");
    match name.rfind('.') {
        Some(index) if index > 0 && index < name.len() - 1 => &name[index..],
        _ => "",
    }
}

/// `extract_repo_path_references` (`:198-222`), over the evidence section of
/// `text` (the whole body when there is no `## Evidence`).
pub fn extract_repo_path_references(text: &str) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for token in backtick_tokens(&extract_evidence_section(text)) {
        let normalized = normalize_backtick_path_token(&token);
        if normalized.is_empty() || seen.contains(&normalized) {
            continue;
        }
        let lower = normalized.to_lowercase();
        if normalized.chars().any(is_py_space)
            || normalized.contains('<')
            || normalized.contains('>')
            || URL_LIKE_PREFIXES
                .iter()
                .any(|prefix| normalized.starts_with(prefix))
            || VAULT_PREFIXES
                .iter()
                .any(|prefix| normalized.starts_with(prefix))
            || EXTERNAL_TEMPLATE_PREFIXES
                .iter()
                .any(|prefix| lower.starts_with(prefix))
            || !normalized.contains('/')
        {
            continue;
        }
        if CODE_SUFFIXES.contains(&path_suffix(&lower))
            || PATH_PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
        {
            seen.insert(normalized.clone());
            refs.push(normalized);
        }
    }
    refs
}

/// `extract_evidence_repo_path_references` (`:110-121`): only an explicit,
/// non-blank `## Evidence` section counts.
pub fn extract_evidence_repo_path_references(text: &str) -> Vec<String> {
    let evidence = extract_section(text, "## Evidence");
    if py_strip(&evidence).is_empty() {
        return Vec::new();
    }
    extract_repo_path_references(&evidence)
}

/// `categorize_split_hints` (`:225-239`).
pub fn categorize_split_hints(missing_paths: &[String]) -> Vec<String> {
    let mut hints: Vec<String> = Vec::new();
    let push = |hint: &str, hints: &mut Vec<String>| {
        if !hints.iter().any(|existing| existing == hint) {
            hints.push(hint.to_string());
        }
    };
    for path in missing_paths {
        let lower = path.to_lowercase();
        if lower.ends_with(".svelte")
            || lower.contains("/components/")
            || lower.contains("/routes/")
        {
            push("ui/rendering", &mut hints);
        }
        if lower.ends_with(".rs") || lower.starts_with("src-tauri/") {
            push("protocol/backend", &mut hints);
        }
        if [".ts", ".tsx", ".js", ".jsx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
            && !lower.contains("components")
        {
            push("command/state integration", &mut hints);
        }
    }
    if hints.is_empty() {
        hints.push("scope-review".to_string());
    }
    hints
}

/// `symbols_from_text` (`:277-290`).
pub fn symbols_from_text(text: &str) -> Vec<String> {
    let mut symbols: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for token in backtick_tokens(text) {
        let cleaned = py_strip(&token)
            .trim_matches(|c| STRIP_PUNCTUATION.contains(c))
            .to_string();
        let Some(first) = cleaned.chars().next() else {
            continue;
        };
        if seen.contains(&cleaned)
            || cleaned.contains('/')
            || cleaned.starts_with("http://")
            || cleaned.starts_with("https://")
        {
            continue;
        }
        if first.is_lowercase() || first.is_uppercase() {
            seen.insert(cleaned.clone());
            symbols.push(cleaned);
        }
    }
    symbols
}

/// `acceptance_symbols` (`:292-293`).
pub fn acceptance_symbols(text: &str) -> Vec<String> {
    symbols_from_text(&extract_acceptance_section(text))
}

// ---------------------------------------------------------------------------
// Issue facts
// ---------------------------------------------------------------------------

/// `PROJECT_PREFIX_RE.match(title)`: the `a-b:` style prefix, without the colon.
fn project_prefix(title: &str) -> Option<&str> {
    let bytes = title.as_bytes();
    let mut index = 0;
    let mut segments = 0;
    loop {
        let start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_lowercase() || bytes[index].is_ascii_digit())
        {
            index += 1;
        }
        if index == start {
            return None;
        }
        segments += 1;
        if index < bytes.len() && bytes[index] == b'-' {
            index += 1;
            continue;
        }
        break;
    }
    if segments >= 2 && index < bytes.len() && bytes[index] == b':' {
        Some(&title[..index])
    } else {
        None
    }
}

/// `infer_project_key` (`:152-159`).
fn infer_project_key(issue: &Map<String, Value>) -> Result<String, OpsError> {
    let explicit = metadata(issue, "project_key", Value::String(String::new()));
    if py_truthy(&explicit) {
        let text = py_str(&explicit)?;
        let explicit = py_strip(&text);
        if !explicit.is_empty() {
            return Ok(explicit.to_string());
        }
    }
    let title = title_text(issue)?;
    let lowered = py_strip(&title).to_lowercase();
    Ok(project_prefix(&lowered).unwrap_or("").to_string())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `needle` followed by a regex `\b` (the needle ends in a word character).
fn found_before_boundary(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(index, _)| {
        !haystack[index + needle.len()..]
            .chars()
            .next()
            .is_some_and(is_word_char)
    })
}

/// `npm\s+pack\b`.
fn found_npm_pack(haystack: &str) -> bool {
    haystack.match_indices("npm").any(|(index, _)| {
        let rest = &haystack[index + "npm".len()..];
        let trimmed = rest.trim_start_matches(is_py_space);
        trimmed.len() < rest.len()
            && trimmed.starts_with("pack")
            && !trimmed["pack".len()..]
                .chars()
                .next()
                .is_some_and(is_word_char)
    })
}

/// `repo_workspace_hint_matches` (`:161-166`).
pub fn repo_workspace_hint_matches(haystack: &str, hint: &str) -> bool {
    if hint == "npm pack" {
        found_npm_pack(haystack)
    } else if REPO_WORKSPACE_HINT_PATTERNS.contains(&hint) {
        found_before_boundary(haystack, hint)
    } else {
        haystack.contains(hint)
    }
}

/// `is_portfolio_release_lane` (`:168-175`).
fn is_portfolio_release_lane(issue: &Map<String, Value>) -> Result<bool, OpsError> {
    if issue.get("project_id").is_some_and(py_truthy) {
        return Ok(false);
    }
    if py_truthy(&metadata(issue, "release_lane_state", Value::Null)) {
        return Ok(true);
    }
    Ok(title_text(issue)?.starts_with("Release lane: publish managed OSS"))
}

/// `requires_repo_workspace` (`:177-184`).
fn requires_repo_workspace(issue: &Map<String, Value>, text: &str) -> Result<bool, OpsError> {
    if let Value::Bool(flag) = metadata(issue, "requires_repo_workspace", Value::Null) {
        return Ok(flag);
    }
    // f"{issue.get('title', '')}": a missing title is "", a null title "None".
    let title = match issue.get("title") {
        None => String::new(),
        Some(Value::Null) => "None".to_string(),
        Some(Value::String(title)) => title.clone(),
        Some(_) => return Err(invalid("issue.title must be a string or null")),
    };
    let haystack = format!("{title}\n{text}").to_lowercase();
    Ok(REPO_WORKSPACE_REQUIRED_HINTS
        .iter()
        .any(|hint| repo_workspace_hint_matches(&haystack, hint)))
}

/// `blocker_state` (`:314-334`) over a supplied status map; an id that is not
/// in the map is unresolved because this port never fetches.
fn blocker_state(
    issue: &Map<String, Value>,
    status_by_id: &Map<String, Value>,
) -> Result<&'static str, OpsError> {
    let mut blocked_ids: Vec<String> = Vec::new();
    for item in as_list(metadata(issue, "blocked_by_issue_ids", Value::Null)) {
        let id = py_str(&item)?;
        if !id.is_empty() {
            blocked_ids.push(id);
        }
    }
    if !blocked_ids.is_empty() {
        for id in &blocked_ids {
            let done = matches!(
                status_by_id.get(id),
                Some(Value::String(status)) if DONE_LIKE_STATUSES.contains(&status.as_str())
            );
            if !done {
                return Ok("blocked_unresolved");
            }
        }
        return Ok("blockers_done");
    }
    if !as_list(metadata(issue, "blocked_by_local", Value::Null)).is_empty() {
        return Ok("blocked_local");
    }
    Ok("no_blockers")
}

/// `finalize_failure` (`:353-377`).
fn finalize_failure(
    result: &mut Map<String, Value>,
    reason_code: &str,
    blocker: &str,
    missing_paths: Option<&[String]>,
    renamed_surfaces: &[Value],
) {
    result.insert("ok".to_string(), json!(false));
    if blocker == "blockers_done" && STALE_AFTER_BLOCKER_DONE.contains(&reason_code) {
        result.insert(
            "reason_code".to_string(),
            json!("stale_evidence_after_blocker_done"),
        );
        result.insert("underlying_reason_code".to_string(), json!(reason_code));
    } else {
        result.insert("reason_code".to_string(), json!(reason_code));
    }
    if let Some(missing) = missing_paths {
        result.insert("missing_paths".to_string(), json!(missing));
        result.insert(
            "split_hints".to_string(),
            json!(categorize_split_hints(missing)),
        );
    }
    if !renamed_surfaces.is_empty() {
        result.insert("renamed_surfaces".to_string(), json!(renamed_surfaces));
    }
}

// ---------------------------------------------------------------------------
// Request decoding
// ---------------------------------------------------------------------------

fn field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a Value, OpsError> {
    request
        .get(name)
        .ok_or_else(|| invalid(format!("missing field: {name}")))
}

fn object_field<'a>(
    request: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Map<String, Value>, OpsError> {
    field(request, name)?
        .as_object()
        .ok_or_else(|| invalid(format!("{name} must be an object")))
}

fn str_field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a str, OpsError> {
    field(request, name)?
        .as_str()
        .ok_or_else(|| invalid(format!("{name} must be a string")))
}

fn string_array(value: &Value, name: &str) -> Result<Vec<String>, OpsError> {
    let items = value
        .as_array()
        .ok_or_else(|| invalid(format!("{name} must be an array of strings")))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| invalid(format!("{name} must be an array of strings")))
        })
        .collect()
}

fn status_map(request: &Map<String, Value>) -> Result<Map<String, Value>, OpsError> {
    match request.get("status_by_id") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => {
            if map
                .values()
                .all(|status| matches!(status, Value::String(_) | Value::Null))
            {
                Ok(map.clone())
            } else {
                Err(invalid("status_by_id values must be strings or null"))
            }
        }
        Some(_) => Err(invalid("status_by_id must be an object")),
    }
}

/// The `evidence_facts` the wrapper computed with the Python predicates.
struct EvidenceFacts {
    workspace_exists: Option<bool>,
    existing_paths: Vec<String>,
    orphaned_paths: Vec<String>,
    /// `missing path -> (successor, successor implements the acceptance section)`.
    rename_map: Vec<(String, String, bool)>,
}

fn evidence_facts(request: &Map<String, Value>) -> Result<EvidenceFacts, OpsError> {
    let facts = object_field(request, "evidence_facts")?;
    let workspace_exists = match facts.get("workspace_exists") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err(invalid("evidence_facts.workspace_exists must be a boolean")),
    };
    let list = |name: &str| -> Result<Vec<String>, OpsError> {
        match facts.get(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(value) => string_array(value, &format!("evidence_facts.{name}")),
        }
    };
    let mut rename_map = Vec::new();
    match facts.get("rename_map") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (missing, entry) in map {
                let entry = entry
                    .as_object()
                    .ok_or_else(|| invalid("evidence_facts.rename_map entries must be objects"))?;
                let successor = str_field(entry, "to")?;
                let implements = field(entry, "implements_acceptance")?
                    .as_bool()
                    .ok_or_else(|| invalid("implements_acceptance must be a boolean"))?;
                if successor.is_empty() {
                    return Err(invalid("a rename successor must not be empty"));
                }
                rename_map.push((missing.clone(), successor.to_string(), implements));
            }
        }
        Some(_) => return Err(invalid("evidence_facts.rename_map must be an object")),
    }
    Ok(EvidenceFacts {
        workspace_exists,
        existing_paths: list("existing_paths")?,
        orphaned_paths: list("orphaned_paths")?,
        rename_map,
    })
}

/// The project the vault wrapper resolved (`null` when there is none).
struct ProjectFacts {
    key: String,
    workspace_path: Option<String>,
}

fn project_facts(request: &Map<String, Value>) -> Result<Option<ProjectFacts>, OpsError> {
    match field(request, "project")? {
        Value::Null => Ok(None),
        Value::Object(project) => {
            let key = str_field(project, "project_key")?.to_string();
            let workspace_path = match field(project, "workspace_path")? {
                Value::Null => None,
                Value::String(path) => Some(path.clone()),
                _ => return Err(invalid("project.workspace_path must be a string or null")),
            };
            Ok(Some(ProjectFacts {
                key,
                workspace_path,
            }))
        }
        _ => Err(invalid("project must be an object or null")),
    }
}

// ---------------------------------------------------------------------------
// evaluate
// ---------------------------------------------------------------------------

/// `evaluate_issue_evidence` (`:421-526`) with the file system answered by facts.
fn evaluate(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = object_field(request, "issue")?;
    let text = str_field(request, "text")?;
    let source = str_field(request, "source")?;
    let project = project_facts(request)?;
    let status_by_id = status_map(request)?;
    let facts = evidence_facts(request)?;

    let refs = extract_evidence_repo_path_references(text);
    let workspace_path = project
        .as_ref()
        .and_then(|project| project.workspace_path.clone());
    validate_facts(&facts, &refs, workspace_path.is_some())?;

    let blocker = blocker_state(issue, &status_by_id)?;
    let project_key = match &project {
        Some(project) => project.key.clone(),
        None => infer_project_key(issue)?,
    };
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert("reason_code".to_string(), Value::Null);
    result.insert("blocker_state".to_string(), json!(blocker));
    result.insert("source".to_string(), json!(source));
    result.insert("project_key".to_string(), json!(project_key));
    result.insert("workspace_path".to_string(), json!(workspace_path));
    result.insert("referenced_paths".to_string(), json!(refs));
    result.insert("missing_paths".to_string(), json!([]));
    result.insert("renamed_surfaces".to_string(), json!([]));
    result.insert("split_hints".to_string(), json!([]));
    let repo_workspace_required = requires_repo_workspace(issue, text)?;
    result.insert(
        "requires_repo_workspace".to_string(),
        json!(repo_workspace_required),
    );

    if blocker == "blocked_unresolved" {
        result.insert("reason_code".to_string(), json!("blocked_but_valid"));
        return Ok(Value::Object(result));
    }
    if is_portfolio_release_lane(issue)? {
        result.insert("requires_repo_workspace".to_string(), json!(false));
        result.insert("reason_code".to_string(), json!("portfolio_release_lane"));
        return Ok(Value::Object(result));
    }

    let workspace_exists = if workspace_path.is_none() {
        None
    } else {
        facts.workspace_exists
    };
    match workspace_exists {
        None => {
            if refs.is_empty() && !repo_workspace_required && project.is_some() {
                result.insert("reason_code".to_string(), json!("no_repo_references"));
                return Ok(Value::Object(result));
            }
            let reason = if repo_workspace_required {
                "repo_workspace_unavailable"
            } else {
                "workspace_unavailable"
            };
            finalize_failure(&mut result, reason, blocker, None, &[]);
            return Ok(Value::Object(result));
        }
        Some(false) => {
            if refs.is_empty() && !repo_workspace_required {
                result.insert("reason_code".to_string(), json!("no_repo_references"));
                return Ok(Value::Object(result));
            }
            let reason = if repo_workspace_required {
                "repo_workspace_missing"
            } else {
                "workspace_missing"
            };
            finalize_failure(&mut result, reason, blocker, None, &[]);
            return Ok(Value::Object(result));
        }
        Some(true) => {}
    }
    if refs.is_empty() {
        result.insert("reason_code".to_string(), json!("no_repo_references"));
        return Ok(Value::Object(result));
    }

    let missing: Vec<String> = refs
        .iter()
        .filter(|reference| !facts.existing_paths.contains(reference))
        .cloned()
        .collect();
    if !missing.is_empty() {
        let mut renamed: Vec<Value> = Vec::new();
        let mut implements_any = false;
        for reference in &missing {
            if let Some((_, successor, implements)) = facts
                .rename_map
                .iter()
                .find(|(from, _, _)| from == reference)
            {
                renamed.push(json!({ "from": reference, "to": successor }));
                implements_any |= *implements;
            }
        }
        if !renamed.is_empty() && renamed.len() == missing.len() {
            let reason = if implements_any {
                "duplicate_already_implemented"
            } else {
                "renamed_surface"
            };
            result.insert("renamed_surfaces".to_string(), json!(renamed));
            finalize_failure(&mut result, reason, blocker, Some(&missing), &renamed);
            return Ok(Value::Object(result));
        }
        finalize_failure(
            &mut result,
            "missing_repo_paths",
            blocker,
            Some(&missing),
            &[],
        );
        return Ok(Value::Object(result));
    }

    if refs.len() >= 2 {
        let orphaned: Vec<String> = refs
            .iter()
            .filter(|reference| facts.orphaned_paths.contains(reference))
            .cloned()
            .collect();
        if !orphaned.is_empty() {
            result.insert("split_hints".to_string(), json!(["ui/rendering"]));
            finalize_failure(
                &mut result,
                "orphaned_component_reference",
                blocker,
                Some(&orphaned),
                &[],
            );
            return Ok(Value::Object(result));
        }
    }

    result.insert("reason_code".to_string(), json!("references_exist"));
    Ok(Value::Object(result))
}

/// Reject fact sets no real workspace can produce.
fn validate_facts(
    facts: &EvidenceFacts,
    refs: &[String],
    has_workspace_path: bool,
) -> Result<(), OpsError> {
    let in_refs = |path: &String| refs.contains(path);
    if has_workspace_path && facts.workspace_exists.is_none() {
        return Err(invalid(
            "evidence_facts.workspace_exists is required when the project has a workspace_path",
        ));
    }
    let workspace_reachable = has_workspace_path && facts.workspace_exists == Some(true);
    if !workspace_reachable
        && (!facts.existing_paths.is_empty()
            || !facts.orphaned_paths.is_empty()
            || !facts.rename_map.is_empty())
    {
        return Err(invalid(
            "evidence_facts describe paths although the workspace is unavailable",
        ));
    }
    if !facts.existing_paths.iter().all(in_refs) {
        return Err(invalid(
            "existing_paths must be a subset of the referenced paths",
        ));
    }
    if !facts
        .orphaned_paths
        .iter()
        .all(|path| facts.existing_paths.contains(path))
    {
        return Err(invalid("orphaned_paths must be a subset of existing_paths"));
    }
    if !facts
        .rename_map
        .iter()
        .all(|(from, _, _)| in_refs(from) && !facts.existing_paths.contains(from))
    {
        return Err(invalid(
            "rename_map keys must be referenced paths that do not exist",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Standalone ops
// ---------------------------------------------------------------------------

fn op_extract_references(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let text = str_field(request, "text")?;
    let refs = match request.get("mode") {
        None | Some(Value::Null) => extract_evidence_repo_path_references(text),
        Some(Value::String(mode)) if mode == "evidence" => {
            extract_evidence_repo_path_references(text)
        }
        Some(Value::String(mode)) if mode == "text" => extract_repo_path_references(text),
        Some(_) => return Err(invalid("mode must be \"evidence\" or \"text\"")),
    };
    Ok(json!(refs))
}

fn op_split_hints(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let missing = string_array(field(request, "missing_paths")?, "missing_paths")?;
    Ok(json!(categorize_split_hints(&missing)))
}

fn op_symbols(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let text = str_field(request, "text")?;
    let symbols = match request.get("mode") {
        None | Some(Value::Null) => symbols_from_text(text),
        Some(Value::String(mode)) if mode == "text" => symbols_from_text(text),
        Some(Value::String(mode)) if mode == "acceptance" => acceptance_symbols(text),
        Some(_) => return Err(invalid("mode must be \"text\" or \"acceptance\"")),
    };
    Ok(json!(symbols))
}

fn op_blocker_state(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let issue = object_field(request, "issue")?;
    Ok(json!(blocker_state(issue, &status_map(request)?)?))
}

fn op_finalize_failure(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let mut result = object_field(request, "result")?.clone();
    let reason_code = str_field(request, "reason_code")?;
    let blocker = str_field(request, "blocker")?;
    let missing = match request.get("missing_paths") {
        None | Some(Value::Null) => None,
        Some(value) => Some(string_array(value, "missing_paths")?),
    };
    let mut renamed: Vec<Value> = Vec::new();
    match request.get("renamed_surfaces") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let entry = item
                    .as_object()
                    .ok_or_else(|| invalid("renamed_surfaces entries must be objects"))?;
                str_field(entry, "from")?;
                str_field(entry, "to")?;
                renamed.push(item.clone());
            }
        }
        Some(_) => return Err(invalid("renamed_surfaces must be an array")),
    }
    if missing.as_ref().is_some_and(|paths| !paths.is_empty()) {
        let referenced = string_array(
            result
                .get("referenced_paths")
                .ok_or_else(|| invalid("missing_paths requires result.referenced_paths"))?,
            "result.referenced_paths",
        )?;
        if !missing
            .iter()
            .flatten()
            .all(|path| referenced.contains(path))
        {
            return Err(invalid(
                "missing_paths must be a subset of result.referenced_paths",
            ));
        }
    }
    if !renamed.is_empty() {
        let Some(paths) = &missing else {
            return Err(invalid("renamed_surfaces requires missing_paths"));
        };
        let from_in_missing = renamed.iter().all(|item| {
            item["from"]
                .as_str()
                .is_some_and(|from| paths.iter().any(|path| path == from))
        });
        if !from_in_missing {
            return Err(invalid(
                "renamed_surfaces must rename paths listed in missing_paths",
            ));
        }
    }
    finalize_failure(
        &mut result,
        reason_code,
        blocker,
        missing.as_deref(),
        &renamed,
    );
    Ok(Value::Object(result))
}

/// A string-or-null field of a finding, as Python's f-string would print it.
fn finding_text(entry: &Map<String, Value>, name: &str) -> Result<Option<String>, OpsError> {
    match entry.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(format!("{name} must be a string or null"))),
    }
}

fn shown(text: &Option<String>) -> &str {
    text.as_deref().unwrap_or("None")
}

/// `format_preflight_comment` (`:529-556`).
fn op_format_comment(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let finding = object_field(request, "finding")?;
    let underlying =
        finding_text(finding, "underlying_reason_code")?.filter(|text| !text.is_empty());
    let reason_code = finding_text(finding, "reason_code")?;
    let reason = underlying.clone().or_else(|| reason_code.clone());
    let blocker_state = finding_text(finding, "blocker_state")?;
    let source = finding_text(finding, "source")?;
    let mut lines: Vec<String> = vec![
        "Issue Evidence Preflight failed.".to_string(),
        String::new(),
        format!("- reason: `{}`", shown(&reason)),
        format!("- blocker_state: `{}`", shown(&blocker_state)),
        format!("- source: `{}`", shown(&source)),
    ];
    if underlying.is_some() {
        lines.push(format!("- dispatch_reason: `{}`", shown(&reason_code)));
    }
    let list = |name: &str| -> Result<Vec<String>, OpsError> {
        match finding.get(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(value) => string_array(value, name),
        }
    };
    let missing = list("missing_paths")?;
    if !missing.is_empty() {
        lines.push("- missing_paths:".to_string());
        lines.extend(missing.iter().map(|path| format!("  - `{path}`")));
    }
    let renamed: Vec<Value> = match finding.get("renamed_surfaces") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(invalid("renamed_surfaces must be an array")),
    };
    if !renamed.is_empty() {
        lines.push("- renamed_surfaces:".to_string());
        for item in &renamed {
            let entry = item
                .as_object()
                .ok_or_else(|| invalid("renamed_surfaces entries must be objects"))?;
            lines.push(format!(
                "  - `{}` -> `{}`",
                shown(&finding_text(entry, "from")?),
                shown(&finding_text(entry, "to")?)
            ));
        }
    }
    let hints = list("split_hints")?;
    if !hints.is_empty() {
        lines.push(format!("- split_hints: {}", hints.join(", ")));
    }
    lines.push(String::new());
    lines.push(
        "Do not start this issue until the evidence is refreshed against the current repo state."
            .to_string(),
    );
    Ok(Value::String(lines.join("\n") + "\n"))
}

/// Run one stdio request.
///
/// `op` is one of `evaluate`, `extract_references`, `split_hints`, `symbols`,
/// `blocker_state`, `finalize_failure` or `format_comment`. A request that is
/// not an object, an unknown `op`, a missing or mistyped field and an
/// impossible fact set are all `invalid_request`; nothing panics.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(invalid("request must be a JSON object"));
    };
    let op = str_field(&request, "op")?;
    match op {
        "evaluate" => evaluate(&request),
        "extract_references" => op_extract_references(&request),
        "split_hints" => op_split_hints(&request),
        "symbols" => op_symbols(&request),
        "blocker_state" => op_blocker_state(&request),
        "finalize_failure" => op_finalize_failure(&request),
        "format_comment" => op_format_comment(&request),
        _ => Err(invalid("unknown op")),
    }
}
