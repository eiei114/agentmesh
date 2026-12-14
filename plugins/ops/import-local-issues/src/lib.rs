//! Document-level half of the vault's `import-local-issues.py`.
//!
//! Port of the pure half of `4_Project/Multica-Agent-Strategy/Scripts/
//! import-local-issues.py`: frontmatter parsing and serialisation, the source
//! digest normalisation, `validate_issue`, the dependency-reference helpers and
//! the metadata projection. Every function keeps the Python behaviour and
//! message strings.
//!
//! This crate performs no I/O. It does not read a Markdown file, run the
//! Multica CLI, write a marker, create or update an issue, or run the importer's
//! `main()`. Everything the Python functions read arrives already loaded in the
//! request:
//!
//! | request field | Python source |
//! | --- | --- |
//! | `text` | the whole Markdown document (`Path.read_text`) |
//! | `lines` | `parse_frontmatter(text)[1]`, the frontmatter lines |
//! | `body` | `parse_frontmatter(text)[2]` |
//! | `markers` | the marker dict handed to `serialize_frontmatter` |
//! | `issue` | a `LocalIssue` (`rel_path`, `frontmatter`, `body`, `source_hash`, ...) |
//! | `project` | a `ManagedProject`; only its `key` is read |
//! | `existing_issue` | one issue payload from `issue list --output json` |
//! | `metadata` | the dict `issue_metadata` returned |
//! | `task_spec_hash` | `task_spec_hash(issue.normalized_source)` |
//!
//! `task_spec_hash`, `list_project_issues`, `create_issue`,
//! `update_existing_issue`, `invalidate_review_approval`, `set_metadata`,
//! `persist_marker_changes`, `update_local_markers` and `main()` stay in the
//! Python wrapper; `task_spec_hash` is supplied as an input field.
//!
//! # Documented divergences
//!
//! The port reproduces Python's `str` semantics for whitespace, line splitting
//! and path stems, but four corners of the Python runtime have no exact
//! equivalent without a Unicode table or arbitrary-precision numbers. None of
//! them is reachable from a real local-issue frontmatter:
//!
//! - `parse_scalar`'s `\d+` test is ASCII-only. Python's `\d` also matches
//!   non-ASCII decimal digits (category Nd) and `int()` converts them.
//! - `parse_scalar`'s `true`/`false` test folds ASCII case only. Python's
//!   `str.lower()` also maps characters such as `ſ` to `s`.
//! - An integer outside the `u64` range is parsed as a float, because
//!   `serde_json`'s default number model has no arbitrary-precision integer.
//! - `metadata_value` and the `stem` helpers follow CPython 3.14. Python's
//!   `json.dumps`/`repr` spelling of a float exponent (`1e+16` against `1e16`)
//!   is not reproduced, and `Path.stem` differs between CPython 3.9 (the vault's
//!   macOS runtime) and 3.14 for names whose only dot is the last character
//!   (`x.`): 3.9 keeps `x.`, 3.14 returns `x`. Real dependency references and
//!   issue filenames carry no trailing dot.
//!
//! A frontmatter value in a set-membership position (`status`, `issue_type`,
//! `version_bump_type`, `pr_mode`, `stack_tool`) that is not a string lands in
//! the "not in" branch. Python raises `TypeError: unhashable type` for a list or
//! object there instead.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// The Python module's `MARKER_KEYS` set.
pub const MARKER_KEYS: [&str; 5] = [
    "multica_issue",
    "multica_issue_id",
    "imported_at",
    "import_status",
    "source_hash",
];

/// The fixed marker order `serialize_frontmatter` appends in.
pub const MARKER_ORDER: [&str; 5] = [
    "multica_issue",
    "multica_issue_id",
    "imported_at",
    "import_status",
    "source_hash",
];

/// The Python module's `REQUIRED_FRONTMATTER` list, in its order.
pub const REQUIRED_FRONTMATTER: [&str; 17] = [
    "title",
    "project_key",
    "issue_type",
    "source_prd",
    "source_design",
    "sequence_index",
    "sequence_total",
    "blocked_by",
    "pr_required",
    "pr_allowed",
    "release_allowed",
    "production_allowed",
    "version_bump_required",
    "version_bump_type",
    "version_bump_reason",
    "package_publish_expected",
    "work_owner",
];

/// The Python module's `VERSION_BUMP_TYPES` set.
pub const VERSION_BUMP_TYPES: [&str; 4] = ["none", "patch", "minor", "major"];

/// The Python module's `PR_MODES` set.
pub const PR_MODES: [&str; 3] = ["single", "stacked", "parallel"];

/// The Python module's `STACK_METADATA_KEYS` list, in its order.
pub const STACK_METADATA_KEYS: [&str; 8] = [
    "pr_mode",
    "stack_tool",
    "stack_group",
    "stack_prefix",
    "stack_order",
    "stack_total",
    "stack_layer",
    "parallel_safe",
];

/// The Python module's `REQUIRED_SECTIONS` list, in its order.
pub const REQUIRED_SECTIONS: [&str; 6] = [
    "## Parent",
    "## What to build",
    "## Acceptance criteria",
    "## Blocked by",
    "## User stories covered",
    "## Notes",
];

/// One local issue as the importer's `LocalIssue` dataclass holds it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocalIssue {
    /// `path`; only `slug_for_issue` reads it, and this port receives the stem.
    pub path: String,
    /// `rel_path`, the vault-relative POSIX path.
    pub rel_path: String,
    /// Parsed frontmatter.
    pub frontmatter: Map<String, Value>,
    /// Markdown body after the closing `---`.
    pub body: String,
    /// Marker-stripped source the digest is taken over.
    pub normalized_source: String,
    /// `sha256:<hex>` of `normalized_source`.
    pub source_hash: String,
}

impl LocalIssue {
    /// Build the issue from its JSON projection.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error when a field has the wrong JSON type.
    pub fn from_json(value: &Value) -> Result<Self, OpsError> {
        let fields = value
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
        let frontmatter = match fields.get("frontmatter") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(OpsError::invalid_request(
                    "issue.frontmatter must be an object",
                ))
            }
        };
        Ok(Self {
            path: optional_string(fields.get("path"), "issue.path")?.unwrap_or_default(),
            rel_path: optional_string(fields.get("rel_path"), "issue.rel_path")?
                .unwrap_or_default(),
            frontmatter,
            body: optional_string(fields.get("body"), "issue.body")?.unwrap_or_default(),
            normalized_source: optional_string(
                fields.get("normalized_source"),
                "issue.normalized_source",
            )?
            .unwrap_or_default(),
            source_hash: optional_string(fields.get("source_hash"), "issue.source_hash")?
                .unwrap_or_default(),
        })
    }
}

/// One `parse_frontmatter` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    /// Parsed key/value pairs.
    pub frontmatter: Map<String, Value>,
    /// The raw frontmatter lines, marker-rewritable.
    pub lines: Vec<String>,
    /// Everything after the closing `---`.
    pub body: String,
}

/// Python's `str.isspace()`.
fn py_is_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000d}'
            | '\u{001c}'..='\u{001f}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// Python's `str.strip()`.
#[must_use]
pub fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

/// Python's `str.lstrip()`.
#[must_use]
pub fn py_lstrip(text: &str) -> &str {
    text.trim_start_matches(py_is_space)
}

/// Python's `str.rstrip()`.
#[must_use]
pub fn py_rstrip(text: &str) -> &str {
    text.trim_end_matches(py_is_space)
}

/// Python's `str.splitlines()`.
#[must_use]
pub fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0_usize;
    let mut iter = text.char_indices().peekable();
    while let Some((index, c)) = iter.next() {
        let boundary = matches!(
            c,
            '\n' | '\r'
                | '\u{000b}'
                | '\u{000c}'
                | '\u{001c}'
                | '\u{001d}'
                | '\u{001e}'
                | '\u{0085}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !boundary {
            continue;
        }
        lines.push(&text[start..index]);
        let mut next = index + c.len_utf8();
        if c == '\r' {
            if let Some(&(following, '\n')) = iter.peek() {
                iter.next();
                next = following + 1;
            }
        }
        start = next;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Python's `Path(name).stem` for a POSIX path, as CPython 3.14 computes it.
#[must_use]
pub fn py_stem(path: &str) -> String {
    let name = posix_name(path);
    match name.rfind('.') {
        Some(index) => {
            let stem = &name[..index];
            if stem.trim_start_matches('.').is_empty() {
                name.to_owned()
            } else {
                stem.to_owned()
            }
        }
        None => name.to_owned(),
    }
}

/// Python's `PurePosixPath(path).name`: the final non-`.` component.
fn posix_name(path: &str) -> &str {
    let mut name = "";
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        name = part;
    }
    name
}

/// Python's truthiness of a JSON value.
#[must_use]
pub fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// Python's `str(value)`.
#[must_use]
pub fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => py_json_dumps(value),
    }
}

/// Python's `json.dumps(value, ensure_ascii=False)`.
fn py_json_dumps(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_json_string(text),
        Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(py_json_dumps).collect();
            format!("[{}]", rendered.join(", "))
        }
        Value::Object(map) => {
            let rendered: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{}: {}", py_json_string(key), py_json_dumps(item)))
                .collect();
            format!("{{{}}}", rendered.join(", "))
        }
    }
}

/// Python's JSON string escaping with `ensure_ascii=False`.
fn py_json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Python's `parse_scalar(raw)`.
#[must_use]
pub fn parse_scalar(raw: &str) -> Value {
    let value = py_strip(raw);
    if value == "[]" {
        return json!([]);
    }
    if value.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if value.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if let Some(number) = parse_python_int(value) {
        return number;
    }
    let chars: Vec<char> = value.chars().collect();
    if let (Some(&first), Some(&last)) = (chars.first(), chars.last()) {
        if first == last && (first == '"' || first == '\'') {
            let inner = chars.get(1..chars.len().saturating_sub(1)).unwrap_or(&[]);
            return Value::String(inner.iter().collect());
        }
    }
    Value::String(value.to_owned())
}

/// Python's `re.fullmatch(r"-?\d+", value)` followed by `int(value)`.
fn parse_python_int(value: &str) -> Option<Value> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if let Ok(number) = value.parse::<i64>() {
        return Some(json!(number));
    }
    if let Ok(number) = value.parse::<u64>() {
        return Some(json!(number));
    }
    value.parse::<f64>().ok().map(|number| json!(number))
}

/// Python's `parse_frontmatter(text)`.
///
/// # Errors
///
/// Returns the Python `ValueError` message when the document has no opener or
/// no closing `---`.
pub fn parse_frontmatter(text: &str) -> Result<Frontmatter, String> {
    let normalized = text.replace("\r\n", "\n");
    if !normalized.starts_with("---\n") {
        return Err("missing YAML frontmatter".to_owned());
    }
    let Some(end) = normalized
        .match_indices("\n---\n")
        .map(|(index, _)| index)
        .find(|index| *index >= 4)
    else {
        return Err("unterminated YAML frontmatter".to_owned());
    };
    let frontmatter_text = &normalized[4..end];
    let body = normalized[end + 5..].to_owned();
    let lines: Vec<String> = py_splitlines(frontmatter_text)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut data = Map::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].as_str();
        if py_strip(line).is_empty() || py_lstrip(line).starts_with('#') {
            index += 1;
            continue;
        }
        let Some(colon) = line.find(':') else {
            index += 1;
            continue;
        };
        let key = py_strip(&line[..colon]).to_owned();
        let raw = &line[colon + 1..];
        if py_strip(raw).is_empty() {
            let mut values = Vec::new();
            let mut next = index + 1;
            while next < lines.len() && lines[next].starts_with("  - ") {
                values.push(parse_scalar(&lines[next][4..]));
                next += 1;
            }
            data.insert(key, Value::Array(values));
            index = next;
        } else {
            data.insert(key, parse_scalar(raw));
            index += 1;
        }
    }
    Ok(Frontmatter {
        frontmatter: data,
        lines,
        body,
    })
}

/// The key a frontmatter line declares, or `None` when it has no colon.
fn line_key(line: &str) -> Option<&str> {
    line.find(':').map(|colon| py_strip(&line[..colon]))
}

/// Python's `serialize_frontmatter(lines, markers)`.
#[must_use]
pub fn serialize_frontmatter(lines: &[String], markers: &Map<String, Value>) -> String {
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + MARKER_ORDER.len());
    for line in lines {
        if line_key(line).is_some_and(|key| MARKER_KEYS.contains(&key)) {
            continue;
        }
        out.push(line.clone());
    }
    for key in MARKER_ORDER {
        if let Some(value) = markers.get(key) {
            out.push(format!("{key}: {}", py_str(value)));
        }
    }
    format!("---\n{}\n---\n", py_rstrip(&out.join("\n")))
}

/// Python's `normalized_source_for_hash(lines, body)`.
#[must_use]
pub fn normalized_source_for_hash(lines: &[String], body: &str) -> String {
    let kept: Vec<&str> = lines
        .iter()
        .filter(|line| !line_key(line).is_some_and(|key| MARKER_KEYS.contains(&key)))
        .map(|line| py_rstrip(line))
        .collect();
    format!(
        "---\n{}\n---\n{}",
        py_rstrip(&kept.join("\n")),
        body.trim_start_matches('\n')
    )
}

/// Whether a frontmatter value is a JSON string contained in `allowed`.
fn string_in(value: Option<&Value>, allowed: &[&str]) -> bool {
    match value {
        Some(Value::String(text)) => allowed.contains(&text.as_str()),
        _ => false,
    }
}

/// Python's `validate_issue(issue, project)`; `project_key` is `project.key`.
#[must_use]
pub fn validate_issue(issue: &LocalIssue, project_key: &str) -> Vec<String> {
    let mut errors = Vec::new();
    let fm = &issue.frontmatter;
    if fm.get("project_key") != Some(&Value::String(project_key.to_owned())) {
        errors.push("project_key mismatch".to_owned());
    }
    if fm.get("ready_for_multica") != Some(&Value::Bool(true)) {
        errors.push("ready_for_multica is not true".to_owned());
        return errors;
    }
    if !string_in(fm.get("status"), &["ready", "blocked"]) {
        errors.push("status is not ready or blocked".to_owned());
        return errors;
    }
    if !string_in(fm.get("issue_type"), &["AFK", "HITL"]) {
        errors.push("issue_type must be AFK or HITL".to_owned());
    }
    for key in REQUIRED_FRONTMATTER {
        if !fm.contains_key(key) {
            errors.push(format!("missing frontmatter: {key}"));
        }
    }
    for section in REQUIRED_SECTIONS {
        if !issue.body.contains(section) {
            errors.push(format!("missing section: {section}"));
        }
    }
    if !string_in(fm.get("version_bump_type"), &VERSION_BUMP_TYPES) {
        errors.push("version_bump_type must be one of none, patch, minor, major".to_owned());
    }
    if fm.get("version_bump_required") == Some(&Value::Bool(true))
        && fm.get("version_bump_type") == Some(&Value::String("none".to_owned()))
    {
        errors.push("version_bump_required true requires patch, minor, or major".to_owned());
    }
    if fm.get("version_bump_required") == Some(&Value::Bool(false))
        && fm.get("version_bump_type") != Some(&Value::String("none".to_owned()))
    {
        errors.push("version_bump_required false requires version_bump_type: none".to_owned());
    }
    if fm.contains_key("pr_mode") && !string_in(fm.get("pr_mode"), &PR_MODES) {
        errors.push("pr_mode must be one of single, stacked, parallel".to_owned());
    }
    if fm.get("pr_mode") == Some(&Value::String("stacked".to_owned())) {
        let stack_tool = fm.get("stack_tool");
        let allowed = matches!(stack_tool, None | Some(Value::Null))
            || stack_tool == Some(&Value::String("gh-stack".to_owned()));
        if !allowed {
            errors.push("stacked pr_mode requires stack_tool: gh-stack".to_owned());
        }
    }
    if fm.get("issue_type") == Some(&Value::String("HITL".to_owned()))
        && fm.get("work_owner") != Some(&Value::String("human".to_owned()))
    {
        errors.push("HITL issue requires work_owner: human".to_owned());
    }
    errors
}

/// Python's `metadata_value(value)`.
#[must_use]
pub fn metadata_value(value: &Value) -> String {
    match value {
        Value::Bool(true) => "true".to_owned(),
        Value::Bool(false) => "false".to_owned(),
        Value::Number(_) | Value::Array(_) | Value::Object(_) => py_json_dumps(value),
        Value::String(text) => text.clone(),
        Value::Null => "None".to_owned(),
    }
}

/// Python's `issue_metadata(issue, blocked_by_issue_ids=..., blocked_by_issue_keys=...)`.
///
/// `task_spec_hash` is the value the vault's `task_spec_hash()` returned for
/// `issue.normalized_source`; `None` becomes the string `"null"`, exactly as
/// Python's `task_spec_hash(...) or "null"`.
#[must_use]
pub fn issue_metadata(
    issue: &LocalIssue,
    blocked_by_issue_ids: &[Value],
    blocked_by_issue_keys: &[Value],
    task_spec_hash: Option<&str>,
) -> Map<String, Value> {
    let fm = &issue.frontmatter;
    let blocked_by_local = match fm.get("blocked_by") {
        Some(value) if py_truthy(Some(value)) => value.clone(),
        _ => json!([]),
    };
    let unblocks_local = match fm.get("unblocks") {
        Some(value) if py_truthy(Some(value)) => value.clone(),
        _ => json!([]),
    };
    let spec_hash = match task_spec_hash {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => "null".to_owned(),
    };
    let mut md = Map::new();
    md.insert("source_kind".to_owned(), json!("local_markdown_issue"));
    md.insert("source_path".to_owned(), json!(issue.rel_path));
    md.insert("source_prd".to_owned(), or_null(fm.get("source_prd")));
    md.insert("source_design".to_owned(), or_null(fm.get("source_design")));
    md.insert("source_hash".to_owned(), json!(issue.source_hash));
    md.insert("task_spec_hash".to_owned(), json!(spec_hash));
    md.insert(
        "dedupe_key".to_owned(),
        json!(format!(
            "{}:{}",
            py_str(fm.get("project_key").unwrap_or(&Value::Null)),
            issue.rel_path
        )),
    );
    md.insert("seeded_from".to_owned(), json!("local_issue_import_seeder"));
    md.insert("issue_type".to_owned(), or_null(fm.get("issue_type")));
    md.insert(
        "sequence_index".to_owned(),
        or_null(fm.get("sequence_index")),
    );
    md.insert(
        "sequence_total".to_owned(),
        or_null(fm.get("sequence_total")),
    );
    md.insert("blocked_by_local".to_owned(), blocked_by_local);
    md.insert("unblocks_local".to_owned(), unblocks_local);
    md.insert("work_owner".to_owned(), or_null(fm.get("work_owner")));
    md.insert("pr_required".to_owned(), or_null(fm.get("pr_required")));
    md.insert("pr_allowed".to_owned(), or_null(fm.get("pr_allowed")));
    md.insert(
        "release_allowed".to_owned(),
        or_null(fm.get("release_allowed")),
    );
    md.insert(
        "production_allowed".to_owned(),
        or_null(fm.get("production_allowed")),
    );
    for key in [
        "version_bump_required",
        "version_bump_type",
        "version_bump_reason",
        "package_publish_expected",
        "inventory_category",
        "review_after_feature",
        "replenishment_wave",
    ] {
        if let Some(value) = fm.get(key) {
            md.insert(key.to_owned(), value.clone());
        }
    }
    for key in STACK_METADATA_KEYS {
        if let Some(value) = fm.get(key) {
            md.insert(key.to_owned(), value.clone());
        }
    }
    if md.get("pr_mode") == Some(&json!("stacked")) && !py_truthy(md.get("stack_tool")) {
        md.insert("stack_tool".to_owned(), json!("gh-stack"));
    }
    if py_truthy(fm.get("source_roadmap")) {
        md.insert(
            "source_roadmap".to_owned(),
            fm.get("source_roadmap").cloned().unwrap_or(Value::Null),
        );
    }
    if !blocked_by_issue_ids.is_empty() {
        md.insert(
            "blocked_by_issue_ids".to_owned(),
            Value::Array(blocked_by_issue_ids.to_vec()),
        );
    }
    if !blocked_by_issue_keys.is_empty() {
        md.insert(
            "blocked_by_issue_keys".to_owned(),
            Value::Array(blocked_by_issue_keys.to_vec()),
        );
    }
    md.retain(|_, value| !value.is_null());
    md
}

/// `fm.get(key)`, defaulting to JSON null.
fn or_null(value: Option<&Value>) -> Value {
    value.cloned().unwrap_or(Value::Null)
}

/// Python's `slug_for_issue(path)`; the caller passes `path.stem`.
#[must_use]
pub fn slug_for_issue(path: &str) -> String {
    py_stem(path)
}

/// Python's `dependency_aliases(ref)`.
#[must_use]
pub fn dependency_aliases(reference: &Value) -> Vec<String> {
    let raw = py_strip(&py_str(reference)).to_owned();
    if raw.is_empty() {
        return Vec::new();
    }
    let normalized = raw.replace('\\', "/");
    let mut aliases = vec![
        raw,
        normalized.clone(),
        py_stem(&normalized),
        if normalized.ends_with(".md") {
            normalized[..normalized.len() - 3].to_owned()
        } else {
            String::new()
        },
    ];
    aliases.retain(|alias| !alias.is_empty());
    let mut deduped: Vec<String> = Vec::with_capacity(aliases.len());
    for alias in aliases {
        if !deduped.contains(&alias) {
            deduped.push(alias);
        }
    }
    deduped
}

/// Python's `resolve_ref(mapping, ref)`.
#[must_use]
pub fn resolve_ref(mapping: &Map<String, Value>, reference: &Value) -> Option<Value> {
    for alias in dependency_aliases(reference) {
        if let Some(found) = mapping.get(&alias) {
            return Some(found.clone());
        }
    }
    None
}

/// Python's `multica_status_for_issue(issue, existing_status=None)`.
#[must_use]
pub fn multica_status_for_issue(
    issue: &LocalIssue,
    existing_status: Option<&Value>,
) -> Option<String> {
    if let Some(status) = existing_status {
        if !status.is_null() {
            return None;
        }
    }
    if issue.frontmatter.get("status") == Some(&json!("blocked")) {
        return Some("blocked".to_owned());
    }
    Some("backlog".to_owned())
}

/// Python's `partial_import(existing_issue, issue, metadata)`.
#[must_use]
pub fn partial_import(
    existing_issue: &Map<String, Value>,
    issue: &LocalIssue,
    metadata: &Map<String, Value>,
) -> bool {
    let empty = Map::new();
    let stored = match existing_issue.get("metadata") {
        Some(Value::Object(map)) => map,
        _ => &empty,
    };
    if !py_truthy(issue.frontmatter.get("multica_issue")) {
        return true;
    }
    stored.len() < 50 && metadata.keys().any(|key| !stored.contains_key(key))
}

/// Handle one request document.
///
/// The request shape is documented in the crate module docs and in
/// `testdata/README.md`.
///
/// # Errors
///
/// Returns an invalid-request error for a request that does not match an
/// operation's input shape, and a failed error when the Python function raises
/// (only `parse_frontmatter` can).
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let fields = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = match fields.get("op") {
        Some(Value::String(op)) => op.as_str(),
        None | Some(Value::Null) => return Err(OpsError::invalid_request("op is required")),
        Some(_) => return Err(OpsError::invalid_request("op must be a string")),
    };
    match op {
        "parse_scalar" => Ok(parse_scalar(&required_string(fields, "raw")?)),
        "parse_frontmatter" => {
            let text = required_string(fields, "text")?;
            let parsed = parse_frontmatter(&text).map_err(OpsError::failed)?;
            Ok(json!({
                "frontmatter": Value::Object(parsed.frontmatter),
                "lines": parsed.lines,
                "body": parsed.body,
            }))
        }
        "serialize_frontmatter" => {
            let lines = string_list(fields.get("lines"), "lines")?;
            let markers = object_field(fields.get("markers"), "markers")?;
            Ok(Value::String(serialize_frontmatter(&lines, &markers)))
        }
        "normalized_source_for_hash" => {
            let lines = string_list(fields.get("lines"), "lines")?;
            let body = required_string(fields, "body")?;
            Ok(Value::String(normalized_source_for_hash(&lines, &body)))
        }
        "validate_issue" => {
            let issue = LocalIssue::from_json(required_field(fields, "issue")?)?;
            let project = object_field(fields.get("project"), "project")?;
            let project_key = match project.get("key") {
                Some(Value::String(key)) => key.clone(),
                None | Some(Value::Null) => {
                    return Err(OpsError::invalid_request("project.key is required"))
                }
                Some(_) => return Err(OpsError::invalid_request("project.key must be a string")),
            };
            Ok(json!(validate_issue(&issue, &project_key)))
        }
        "dependency_aliases" => {
            let reference = required_field(fields, "ref")?;
            Ok(json!(dependency_aliases(reference)))
        }
        "slug_for_issue" => Ok(Value::String(slug_for_issue(&required_string(
            fields, "path",
        )?))),
        "resolve_ref" => {
            let mapping = object_field(fields.get("mapping"), "mapping")?;
            let reference = required_field(fields, "ref")?;
            Ok(resolve_ref(&mapping, reference).unwrap_or(Value::Null))
        }
        "multica_status_for_issue" => {
            let issue = LocalIssue::from_json(required_field(fields, "issue")?)?;
            Ok(
                match multica_status_for_issue(&issue, fields.get("existing_status")) {
                    Some(status) => Value::String(status),
                    None => Value::Null,
                },
            )
        }
        "partial_import" => {
            let existing_issue = object_field(fields.get("existing_issue"), "existing_issue")?;
            let issue = LocalIssue::from_json(required_field(fields, "issue")?)?;
            let metadata = object_field(fields.get("metadata"), "metadata")?;
            Ok(Value::Bool(partial_import(
                &existing_issue,
                &issue,
                &metadata,
            )))
        }
        "issue_metadata" => {
            let issue = LocalIssue::from_json(required_field(fields, "issue")?)?;
            let ids = array_field(fields.get("blocked_by_issue_ids"), "blocked_by_issue_ids")?;
            let keys = array_field(fields.get("blocked_by_issue_keys"), "blocked_by_issue_keys")?;
            let spec_hash = optional_string(fields.get("task_spec_hash"), "task_spec_hash")?;
            Ok(Value::Object(issue_metadata(
                &issue,
                &ids,
                &keys,
                spec_hash.as_deref(),
            )))
        }
        "metadata_value" => Ok(Value::String(metadata_value(present_field(
            fields, "value",
        )?))),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn required_field<'a>(fields: &'a Map<String, Value>, field: &str) -> Result<&'a Value, OpsError> {
    match fields.get(field) {
        None | Some(Value::Null) => Err(OpsError::invalid_request(format!("{field} is required"))),
        Some(value) => Ok(value),
    }
}

/// A field that must be present but may be JSON null, because the Python
/// function accepts `None` as a real value.
fn present_field<'a>(fields: &'a Map<String, Value>, field: &str) -> Result<&'a Value, OpsError> {
    fields
        .get(field)
        .ok_or_else(|| OpsError::invalid_request(format!("{field} is required")))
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

fn object_field(value: Option<&Value>, field: &str) -> Result<Map<String, Value>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an object"
        ))),
    }
}

fn array_field(value: Option<&Value>, field: &str) -> Result<Vec<Value>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an array"
        ))),
    }
}

fn string_list(value: Option<&Value>, field: &str) -> Result<Vec<String>, OpsError> {
    let items = array_field(value, field)?;
    items
        .into_iter()
        .map(|item| match item {
            Value::String(text) => Ok(text),
            _ => Err(OpsError::invalid_request(format!(
                "{field} must contain only strings"
            ))),
        })
        .collect()
}

#[cfg(test)]
mod tests;
