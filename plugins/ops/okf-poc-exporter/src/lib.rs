//! OKF PoC bundle exporter core (unstable).
//!
//! This crate ports the deterministic core of `okf_poc_exporter.py`: contract
//! parsing, allowlist glob matching, frontmatter parsing, type/status
//! classification, slugging, wikilink conversion, note/index/log rendering and
//! the normalized bundle hash. Python remains authoritative until a separate
//! owner decision switches a caller.
//!
//! The crate is pure: no file, clock, process, network or Multica access.
//! Directory discovery, file reads and writes, output cleaning, timestamps and
//! the CLI stay in Python; the request carries the contract markdown, the
//! source texts and the generated timestamp instead.
//!
//! Type boundary: frontmatter values reaching `str()` in Python are rendered
//! the way Python does for strings, booleans, `null`, integers, lists and
//! objects; floats are rejected as `invalid_request`. The Decision Record
//! normalization is delegated to `agentmesh-ops-okf-decision-contract`, so its
//! own type boundary (token fields must be strings or `null`) applies.

use std::collections::BTreeMap;

use agentmesh_ops_kit::{ErrorKind, OpsError};
use agentmesh_ops_okf_decision_contract as decision_contract;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `EXPORTER_NAME`.
pub const EXPORTER_NAME: &str = "okf-poc-exporter";
/// `EXPORTER_VERSION`.
pub const EXPORTER_VERSION: &str = "okf-poc-exporter.v2";
/// `DEFAULT_CONTRACT`.
pub const DEFAULT_CONTRACT: &str =
    "4_Project/Multica-Agent-Strategy/Research/okf-poc-schema-and-evaluation-set-v1.md";
/// `DEFAULT_OUTPUT`.
pub const DEFAULT_OUTPUT: &str = ".okf/poc";

const DEFAULT_TYPES: [&str; 9] = [
    "Project",
    "Decision",
    "Issue",
    "Concept",
    "Reference",
    "Playbook",
    "AgentRun",
    "Source",
    "Status",
];
const DEFAULT_STATUSES: [&str; 13] = [
    "draft",
    "candidate",
    "adopted",
    "active",
    "imported",
    "in_progress",
    "in_review",
    "done",
    "blocked",
    "stale",
    "archived",
    "superseded",
    "deprecated",
];

/// Parsed allowlist contract (`Contract`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contract {
    pub schema_version: String,
    pub include_globs: Vec<String>,
    pub exclude_globs: Vec<String>,
    pub type_vocabulary: Vec<String>,
    pub status_vocabulary: Vec<String>,
}

/// One derived wikilink record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub target: String,
    pub label: String,
    pub source: String,
}

/// `SourceNote` without the filesystem-only `path` and the raw bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceNote {
    pub rel_path: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub frontmatter: Map<String, Value>,
    #[serde(default)]
    pub body: String,
    pub okf_type: String,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub record_status: Option<String>,
    #[serde(default)]
    pub decision_kind: Option<String>,
    #[serde(default)]
    pub recorded_by: Option<String>,
    #[serde(default)]
    pub review_status: Option<String>,
    #[serde(default)]
    pub adoption_mode: Option<String>,
    #[serde(default)]
    pub impact: Option<String>,
    #[serde(default)]
    pub source_refs: Vec<String>,
    #[serde(default)]
    pub supersedes: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source_hash: String,
    pub okf_id: String,
    pub output_rel: String,
}

/// `ExportedNote`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedNote {
    pub source: SourceNote,
    pub converted_body: String,
    pub content_hash: String,
    #[serde(default)]
    pub links: Vec<Link>,
}

fn failed(message: impl Into<String>) -> OpsError {
    OpsError::failed(message)
}

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Dispatch one stdio request.
///
/// # Errors
///
/// `invalid_request` for a malformed request, `failed` for Python's
/// `ExportError`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(invalid("request must be a JSON object"));
    };
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("op must be a string"))?;
    match op {
        "load_contract" => Ok(to_value(&load_contract(str_field(&request, "markdown")?)?)),
        "parse_frontmatter" => {
            let (frontmatter, body) = parse_frontmatter(
                str_field(&request, "text")?,
                str_field(&request, "rel_path")?,
            )?;
            Ok(json!([Value::Object(frontmatter), body]))
        }
        "parse_scalar" => parse_scalar(str_field(&request, "value")?),
        "infer_type" => Ok(json!(infer_type(
            str_field(&request, "rel_path")?,
            &object_field(&request, "frontmatter")?
        )?)),
        "normalize_status" => {
            let value = request.get("value").unwrap_or(&Value::Null);
            Ok(json!(normalize_status(
                value,
                str_field(&request, "okf_type")?
            )?))
        }
        "slugify" => Ok(json!(slugify(str_field(&request, "value")?))),
        "path_matches" => Ok(Value::Bool(path_matches(
            str_field(&request, "pattern")?,
            str_field(&request, "rel_path")?,
        ))),
        "is_excluded" => {
            let contract = contract_field(&request)?;
            Ok(is_excluded(&contract, str_field(&request, "rel_path")?)
                .map_or(Value::Null, |p| json!(p)))
        }
        "is_allowed" => {
            let contract = contract_field(&request)?;
            Ok(Value::Bool(is_allowed(
                &contract,
                str_field(&request, "rel_path")?,
            )))
        }
        "heading_anchor" => Ok(json!(heading_anchor(str_field(&request, "heading")?))),
        "markdown_rel_link" => {
            let heading = match request.get("heading") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.as_str()),
                Some(_) => return Err(invalid("heading must be a string or null")),
            };
            Ok(json!(markdown_rel_link(
                str_field(&request, "from_output_rel")?,
                str_field(&request, "to_output_rel")?,
                heading
            )))
        }
        "yaml_quote" => Ok(json!(yaml_quote(str_field(&request, "value")?))),
        "yaml_list" => {
            let items = string_array_field(&request, "items")?;
            let indent = match request.get("indent") {
                None | Some(Value::Null) => "",
                Some(Value::String(text)) => text.as_str(),
                Some(_) => return Err(invalid("indent must be a string")),
            };
            Ok(json!(yaml_list(&items, indent)))
        }
        "note_from_text" => {
            let contract = contract_field(&request)?;
            let note = note_from_text(
                &contract,
                str_field(&request, "rel_path")?,
                str_field(&request, "text")?,
            )?;
            Ok(to_value(&note))
        }
        "convert_wikilinks" => {
            let contract = contract_field(&request)?;
            let inputs = sources_field(&request)?;
            let notes = build_notes(&contract, &inputs, false)?;
            let rel_path = str_field(&request, "rel_path")?;
            let source = notes
                .iter()
                .find(|note| note.rel_path == rel_path)
                .ok_or_else(|| invalid("rel_path must name one of the sources"))?;
            let maps = build_link_maps(&notes);
            let (converted, links) = convert_wikilinks(source, &notes, &maps)?;
            Ok(json!([converted, to_value(&links)]))
        }
        "plan_bundle" => {
            let contract = contract_field(&request)?;
            let inputs = sources_field(&request)?;
            let generated_at = str_field(&request, "generated_at")?;
            let filter = match request.get("filter_unimportant_issues") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err(invalid("filter_unimportant_issues must be a boolean")),
            };
            plan_bundle(&contract, &inputs, generated_at, filter)
        }
        "render_exported_note" => {
            let note: ExportedNote = typed_field(&request, "note")?;
            Ok(json!(render_exported_note(
                &note,
                str_field(&request, "generated_at")?
            )))
        }
        "render_index" => {
            let exported: Vec<ExportedNote> = typed_field(&request, "exported")?;
            let contract = contract_field(&request)?;
            Ok(json!(render_index(
                &exported,
                str_field(&request, "generated_at")?,
                &contract
            )))
        }
        "render_log" => {
            let exported: Vec<ExportedNote> = typed_field(&request, "exported")?;
            let contract = contract_field(&request)?;
            Ok(json!(render_log(
                &exported,
                str_field(&request, "generated_at")?,
                &contract
            )))
        }
        "normalize_bundle_file" => Ok(json!(normalize_bundle_file(str_field(&request, "text")?))),
        "normalized_bundle_hash" => {
            let files = files_field(&request, "files")?;
            Ok(json!(normalized_bundle_hash(&files)))
        }
        "source_is_important_issue" => {
            let note = object_field(&request, "note")?;
            let frontmatter = match note.get("frontmatter") {
                None => Map::new(),
                Some(Value::Object(map)) => map.clone(),
                Some(_) => return Err(invalid("note.frontmatter must be an object")),
            };
            let status = note
                .get("status")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("note.status must be a string"))?;
            Ok(Value::Bool(source_is_important_issue(&frontmatter, status)))
        }
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn str_field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a str, OpsError> {
    request
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{name} must be a string")))
}

fn object_field(request: &Map<String, Value>, name: &str) -> Result<Map<String, Value>, OpsError> {
    request
        .get(name)
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| invalid(format!("{name} must be an object")))
}

fn typed_field<T: serde::de::DeserializeOwned>(
    request: &Map<String, Value>,
    name: &str,
) -> Result<T, OpsError> {
    let value = request
        .get(name)
        .ok_or_else(|| invalid(format!("{name} is required")))?;
    serde_json::from_value(value.clone()).map_err(|err| invalid(format!("{name}: {err}")))
}

fn contract_field(request: &Map<String, Value>) -> Result<Contract, OpsError> {
    typed_field(request, "contract")
}

fn string_array_field(request: &Map<String, Value>, name: &str) -> Result<Vec<String>, OpsError> {
    typed_field(request, name)
}

fn files_field(
    request: &Map<String, Value>,
    name: &str,
) -> Result<BTreeMap<String, String>, OpsError> {
    typed_field(request, name)
}

/// One supplied source: its vault-relative path and text.
#[derive(Debug, Clone, Deserialize)]
pub struct SourceInput {
    pub rel_path: String,
    pub text: String,
}

fn sources_field(request: &Map<String, Value>) -> Result<Vec<SourceInput>, OpsError> {
    typed_field(request, "sources")
}

// ---------------------------------------------------------------------------
// Python string helpers
// ---------------------------------------------------------------------------

/// Python `str.isspace()` for one character.
fn py_isspace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_isspace)
}

fn py_lstrip(text: &str) -> &str {
    text.trim_start_matches(py_isspace)
}

fn py_rstrip(text: &str) -> &str {
    text.trim_end_matches(py_isspace)
}

fn strip_quotes(text: &str) -> &str {
    text.trim_matches(|c| c == '"' || c == '\'')
}

/// Python `str.splitlines()`.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(&text[start..index]);
            let mut end = index + c.len_utf8();
            if c == '\r' {
                if let Some(&(next_index, '\n')) = chars.peek() {
                    chars.next();
                    end = next_index + 1;
                }
            }
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

fn py_repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_repr(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        Value::Number(_) => Err(invalid("floating point values are not supported")),
        Value::String(text) => Ok(py_repr_str(text)),
        Value::Array(items) => {
            let parts: Result<Vec<String>, OpsError> = items.iter().map(py_repr).collect();
            Ok(format!("[{}]", parts?.join(", ")))
        }
        Value::Object(map) => {
            let parts: Result<Vec<String>, OpsError> = map
                .iter()
                .map(|(key, item)| Ok(format!("{}: {}", py_repr_str(key), py_repr(item)?)))
                .collect();
            Ok(format!("{{{}}}", parts?.join(", ")))
        }
    }
}

/// Python `str(value)`.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        other => py_repr(other),
    }
}

/// Python truthiness.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn sha256_bytes(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

// ---------------------------------------------------------------------------
// pathlib helpers (PurePosixPath, plus the Windows `Path` stem used for titles)
// ---------------------------------------------------------------------------

/// `PurePosixPath(path).as_posix()`.
fn posix_normalize(path: &str) -> String {
    let leading = if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        if leading.is_empty() {
            ".".to_owned()
        } else {
            leading.to_owned()
        }
    } else {
        format!("{leading}{}", parts.join("/"))
    }
}

fn posix_name(normalized: &str) -> &str {
    if normalized == "." {
        return "";
    }
    normalized.rsplit('/').next().unwrap_or("")
}

fn suffix_len(name: &str) -> usize {
    match name.rfind('.') {
        Some(index) if index > 0 && index < name.len() - 1 => name.len() - index,
        _ => 0,
    }
}

/// `PurePosixPath(path).stem`.
fn posix_stem(path: &str) -> String {
    let normalized = posix_normalize(path);
    let name = posix_name(&normalized);
    name[..name.len() - suffix_len(name)].to_owned()
}

/// `PurePosixPath(path).with_suffix("").as_posix()`.
fn posix_without_suffix(path: &str) -> Result<String, OpsError> {
    let normalized = posix_normalize(path);
    let name = posix_name(&normalized);
    if name.is_empty() {
        return Err(failed(format!(
            "PurePosixPath('{normalized}') has an empty name"
        )));
    }
    Ok(normalized[..normalized.len() - suffix_len(name)].to_owned())
}

/// `Path(rel_path).stem` where Python runs on Windows (both separators).
fn windows_stem(path: &str) -> String {
    let name = path
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or("");
    name[..name.len() - suffix_len(name)].to_owned()
}

/// `urllib.parse.quote` with the default `safe="/"`.
fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~' | b'/') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Contract parsing
// ---------------------------------------------------------------------------

fn extract_contract_yaml(markdown: &str) -> Result<Vec<&str>, OpsError> {
    let mut in_fence = false;
    let mut block: Vec<&str> = Vec::new();
    for line in py_splitlines(markdown) {
        let stripped = py_strip(line);
        if stripped.starts_with("```yaml") || stripped == "```yml" {
            in_fence = true;
            block = Vec::new();
            continue;
        }
        if in_fence && stripped == "```" {
            if block.iter().any(|item| item.contains("okf_poc_contract:")) {
                return Ok(block);
            }
            in_fence = false;
            block = Vec::new();
            continue;
        }
        if in_fence {
            block.push(line);
        }
    }
    Err(failed(
        "contract yaml block containing okf_poc_contract was not found",
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Include,
    Exclude,
    TypeVocabulary,
    StatusVocabulary,
}

/// `(?:-\s+)?glob:\s*(.+)$` on an already stripped line.
fn glob_value(stripped: &str) -> Option<&str> {
    let after_prefix = stripped
        .strip_prefix('-')
        .filter(|rest| rest.starts_with(py_isspace))
        .map(py_lstrip);
    let candidate = after_prefix
        .and_then(|rest| rest.strip_prefix("glob:"))
        .or_else(|| stripped.strip_prefix("glob:"))?;
    // `.+` needs one character after the key; the line is already stripped.
    Some(py_lstrip(candidate)).filter(|value| !value.is_empty())
}

/// `([A-Za-z][A-Za-z0-9_]*):\s+` on an already stripped line.
fn type_name(stripped: &str) -> Option<&str> {
    let mut chars = stripped.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end = first.len_utf8();
    for (index, c) in chars {
        if c.is_ascii_alphanumeric() || c == '_' {
            end = index + c.len_utf8();
        } else {
            break;
        }
    }
    let rest = stripped[end..].strip_prefix(':')?;
    if rest.starts_with(py_isspace) {
        Some(&stripped[..end])
    } else {
        None
    }
}

/// `-\s+(.+)$` on an already stripped line.
fn list_item(stripped: &str) -> Option<&str> {
    let rest = stripped.strip_prefix('-')?;
    if !rest.starts_with(py_isspace) {
        return None;
    }
    Some(py_lstrip(rest)).filter(|value| !value.is_empty())
}

/// `load_contract`, taking the contract markdown text instead of a path.
pub fn load_contract(markdown: &str) -> Result<Contract, OpsError> {
    let markdown = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let lines = extract_contract_yaml(markdown)?;

    let mut schema_version = "okf-poc-contract.v1".to_owned();
    let mut include_globs: Vec<String> = Vec::new();
    let mut exclude_globs: Vec<String> = Vec::new();
    let mut type_vocabulary: Vec<String> = Vec::new();
    let mut status_vocabulary: Vec<String> = Vec::new();
    let mut section: Option<Section> = None;

    for line in lines {
        let stripped = py_strip(line);
        if stripped.starts_with("schema_version:") {
            if let Some((_, value)) = stripped.split_once(':') {
                schema_version = strip_quotes(py_strip(value)).to_owned();
            }
        }
        match stripped {
            "include:" => {
                section = Some(Section::Include);
                continue;
            }
            "exclude:" => {
                section = Some(Section::Exclude);
                continue;
            }
            "type_vocabulary:" => {
                section = Some(Section::TypeVocabulary);
                continue;
            }
            "status_vocabulary:" => {
                section = Some(Section::StatusVocabulary);
                continue;
            }
            "decision_record_contract:" => {
                section = None;
                continue;
            }
            _ => {}
        }
        if stripped.starts_with("graph_edge_required_fields:") {
            section = None;
            continue;
        }
        match section {
            Some(Section::Include | Section::Exclude) => {
                if let Some(value) = glob_value(stripped) {
                    let glob = strip_quotes(py_strip(value)).to_owned();
                    if section == Some(Section::Include) {
                        include_globs.push(glob);
                    } else {
                        exclude_globs.push(glob);
                    }
                }
            }
            Some(Section::TypeVocabulary) => {
                if let Some(name) = type_name(stripped) {
                    type_vocabulary.push(name.to_owned());
                }
            }
            Some(Section::StatusVocabulary) => {
                if let Some(value) = list_item(stripped) {
                    status_vocabulary.push(strip_quotes(py_strip(value)).to_owned());
                }
            }
            None => {}
        }
    }

    if include_globs.is_empty() || exclude_globs.is_empty() {
        return Err(failed(
            "contract allowlist include/exclude globs were not parsed",
        ));
    }
    if type_vocabulary.is_empty() {
        type_vocabulary = DEFAULT_TYPES
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
    }
    if status_vocabulary.is_empty() {
        status_vocabulary = DEFAULT_STATUSES
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
    }
    Ok(Contract {
        schema_version,
        include_globs,
        exclude_globs,
        type_vocabulary,
        status_vocabulary,
    })
}

// ---------------------------------------------------------------------------
// Glob matching (`fnmatch.fnmatchcase` per segment, `**` across segments)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Star,
    Any,
    Literal(char),
    Class {
        negated: bool,
        singles: Vec<char>,
        ranges: Vec<(char, char)>,
    },
    Never,
}

#[derive(Clone, Copy)]
enum Elem {
    Ch(char),
    Join,
}

fn parse_class(pattern: &[char], start: usize) -> Option<(Token, usize)> {
    let n = pattern.len();
    let mut j = start;
    if j < n && pattern[j] == '!' {
        j += 1;
    }
    if j < n && pattern[j] == ']' {
        j += 1;
    }
    while j < n && pattern[j] != ']' {
        j += 1;
    }
    if j >= n {
        return None;
    }
    let negated = pattern[start] == '!';
    let stuff = &pattern[start..j];
    let mut chunks: Vec<Vec<char>> = Vec::new();
    if stuff.contains(&'-') {
        let mut i = start;
        let mut k = if negated { start + 2 } else { start + 1 };
        loop {
            let found = if k < j {
                pattern[k..j].iter().position(|c| *c == '-').map(|p| p + k)
            } else {
                None
            };
            let Some(dash) = found else { break };
            chunks.push(pattern[i..dash].to_vec());
            i = dash + 1;
            k = dash + 3;
        }
        let chunk = pattern[i..j].to_vec();
        if chunk.is_empty() {
            if let Some(last) = chunks.last_mut() {
                last.push('-');
            }
        } else {
            chunks.push(chunk);
        }
        // Drop empty ranges, as `fnmatch.translate` does.
        let mut k = chunks.len();
        while k > 1 {
            k -= 1;
            let (Some(&left), Some(&right)) = (chunks[k - 1].last(), chunks[k].first()) else {
                continue;
            };
            if left > right {
                let mut merged = chunks[k - 1][..chunks[k - 1].len() - 1].to_vec();
                merged.extend_from_slice(&chunks[k][1..]);
                chunks[k - 1] = merged;
                chunks.remove(k);
            }
        }
        if negated {
            if let Some(first) = chunks.first_mut() {
                if !first.is_empty() {
                    first.remove(0);
                }
            }
        }
    } else {
        let chars: Vec<char> = if negated {
            stuff[1..].to_vec()
        } else {
            stuff.to_vec()
        };
        chunks.push(chars);
    }

    let mut elems: Vec<Elem> = Vec::new();
    for (index, chunk) in chunks.iter().enumerate() {
        if index > 0 {
            elems.push(Elem::Join);
        }
        elems.extend(chunk.iter().map(|c| Elem::Ch(*c)));
    }
    let mut singles = Vec::new();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < elems.len() {
        match (elems[i], elems.get(i + 1), elems.get(i + 2)) {
            (Elem::Ch(low), Some(Elem::Join), Some(Elem::Ch(high))) => {
                ranges.push((low, *high));
                i += 3;
            }
            (Elem::Ch(c), _, _) => {
                singles.push(c);
                i += 1;
            }
            (Elem::Join, _, _) => {
                singles.push('-');
                i += 1;
            }
        }
    }
    let token = if singles.is_empty() && ranges.is_empty() && !negated {
        Token::Never
    } else {
        Token::Class {
            negated,
            singles,
            ranges,
        }
    };
    Some((token, j + 1))
}

fn tokenize_glob(part: &str) -> Vec<Token> {
    let pattern: Vec<char> = part.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < pattern.len() {
        let c = pattern[i];
        i += 1;
        match c {
            '*' => {
                if tokens.last() != Some(&Token::Star) {
                    tokens.push(Token::Star);
                }
            }
            '?' => tokens.push(Token::Any),
            '[' => match parse_class(&pattern, i) {
                Some((token, next)) => {
                    tokens.push(token);
                    i = next;
                }
                None => tokens.push(Token::Literal('[')),
            },
            other => tokens.push(Token::Literal(other)),
        }
    }
    tokens
}

fn token_matches(token: &Token, c: char) -> bool {
    match token {
        Token::Any => true,
        Token::Literal(expected) => *expected == c,
        Token::Class {
            negated,
            singles,
            ranges,
        } => {
            let inside =
                singles.contains(&c) || ranges.iter().any(|(low, high)| *low <= c && c <= *high);
            inside != *negated
        }
        Token::Star | Token::Never => false,
    }
}

fn fnmatchcase(tokens: &[Token], text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let (mut ti, mut si) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    loop {
        if si < chars.len() {
            if ti < tokens.len() {
                if tokens[ti] == Token::Star {
                    star = Some((ti, si));
                    ti += 1;
                    continue;
                }
                if token_matches(&tokens[ti], chars[si]) {
                    ti += 1;
                    si += 1;
                    continue;
                }
            }
            match star {
                Some((star_ti, star_si)) => {
                    star = Some((star_ti, star_si + 1));
                    ti = star_ti + 1;
                    si = star_si + 1;
                }
                None => return false,
            }
        } else {
            while ti < tokens.len() && tokens[ti] == Token::Star {
                ti += 1;
            }
            return ti == tokens.len();
        }
    }
}

enum GlobPart {
    DoubleStar,
    Tokens(Vec<Token>),
}

fn match_parts(parts: &[GlobPart], pi: usize, rel: &[&str], ri: usize) -> bool {
    if pi == parts.len() {
        return ri == rel.len();
    }
    match &parts[pi] {
        GlobPart::DoubleStar => (ri..=rel.len()).any(|next| match_parts(parts, pi + 1, rel, next)),
        GlobPart::Tokens(tokens) => {
            if ri >= rel.len() {
                return false;
            }
            if !fnmatchcase(tokens, rel[ri]) {
                return false;
            }
            match_parts(parts, pi + 1, rel, ri + 1)
        }
    }
}

/// `path_matches`.
pub fn path_matches(pattern: &str, rel_path: &str) -> bool {
    let rel = rel_path.replace('\\', "/");
    let parts: Vec<GlobPart> = pattern
        .split('/')
        .map(|part| {
            if part == "**" {
                GlobPart::DoubleStar
            } else {
                GlobPart::Tokens(tokenize_glob(part))
            }
        })
        .collect();
    let rel_parts: Vec<&str> = rel.split('/').collect();
    match_parts(&parts, 0, &rel_parts, 0)
}

/// `is_excluded`: the first exclude glob matching the path or its lowercase.
pub fn is_excluded<'a>(contract: &'a Contract, rel_path: &str) -> Option<&'a str> {
    let rel_lower = rel_path.to_lowercase();
    contract
        .exclude_globs
        .iter()
        .find(|pattern| {
            path_matches(pattern, rel_path) || path_matches(&pattern.to_lowercase(), &rel_lower)
        })
        .map(String::as_str)
}

/// `is_allowed`.
pub fn is_allowed(contract: &Contract, rel_path: &str) -> bool {
    contract
        .include_globs
        .iter()
        .any(|pattern| path_matches(pattern, rel_path))
}

// ---------------------------------------------------------------------------
// Frontmatter
// ---------------------------------------------------------------------------

fn has_balanced_scalar(value: &str) -> bool {
    let count = |needle: char| value.chars().filter(|c| *c == needle).count();
    count('[') == count(']')
        && count('{') == count('}')
        && count('"') % 2 == 0
        && count('\'') % 2 == 0
}

/// `parse_scalar`.
pub fn parse_scalar(value: &str) -> Result<Value, OpsError> {
    let value = py_strip(value);
    if value.is_empty() {
        return Ok(Value::String(String::new()));
    }
    if !has_balanced_scalar(value) {
        return Err(failed(format!("malformed frontmatter scalar: {value}")));
    }
    if value == "null" || value == "~" {
        return Ok(Value::Null);
    }
    let lowered = value.to_lowercase();
    if lowered == "true" {
        return Ok(Value::Bool(true));
    }
    if lowered == "false" {
        return Ok(Value::Bool(false));
    }
    let drop_outer = |text: &str| -> String {
        let mut chars = text.chars();
        chars.next();
        chars.next_back();
        chars.as_str().to_owned()
    };
    if (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''))
    {
        return Ok(Value::String(drop_outer(value)));
    }
    if value.starts_with('[') && value.ends_with(']') {
        let inner = drop_outer(value);
        let inner = py_strip(&inner);
        if inner.is_empty() {
            return Ok(Value::Array(Vec::new()));
        }
        return Ok(Value::Array(
            inner
                .split(',')
                .map(|item| Value::String(strip_quotes(py_strip(item)).to_owned()))
                .collect(),
        ));
    }
    Ok(Value::String(value.to_owned()))
}

fn push_list_item(data: &mut Map<String, Value>, key: &str, item: Value) {
    let entry = data
        .entry(key.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !entry.is_array() {
        *entry = Value::Array(Vec::new());
    }
    if let Value::Array(items) = entry {
        items.push(item);
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `parse_frontmatter`: the frontmatter mapping and the body.
pub fn parse_frontmatter(
    text: &str,
    rel_path: &str,
) -> Result<(Map<String, Value>, String), OpsError> {
    let normalized = normalize_newlines(text);
    if !normalized.starts_with("---\n") {
        return Ok((Map::new(), normalized));
    }
    let lines: Vec<&str> = normalized.split('\n').collect();
    let close_index = (1..lines.len())
        .find(|index| py_strip(lines[*index]) == "---")
        .ok_or_else(|| {
            failed(format!(
                "malformed frontmatter in {rel_path}: missing closing ---"
            ))
        })?;

    let mut data: Map<String, Value> = Map::new();
    let mut current_key: Option<String> = None;
    for raw in &lines[1..close_index] {
        if py_strip(raw).is_empty() || py_lstrip(raw).starts_with('#') {
            continue;
        }
        if raw.starts_with([' ', '\t']) {
            let Some(key) = current_key.as_deref() else {
                return Err(failed(format!(
                    "malformed frontmatter in {rel_path}: indented value without key"
                )));
            };
            let stripped = py_strip(raw);
            if let Some(item) = stripped.strip_prefix("- ") {
                push_list_item(&mut data, key, parse_scalar(py_strip(item))?);
            } else if stripped.contains(':') {
                push_list_item(&mut data, key, Value::String(stripped.to_owned()));
            } else {
                return Err(failed(format!(
                    "malformed frontmatter in {rel_path}: unsupported indented line `{stripped}`"
                )));
            }
            continue;
        }
        let Some((key, value)) = raw.split_once(':') else {
            return Err(failed(format!(
                "malformed frontmatter in {rel_path}: expected `key: value`, got `{raw}`"
            )));
        };
        let key = py_strip(key);
        if !valid_key(key) {
            return Err(failed(format!(
                "malformed frontmatter in {rel_path}: invalid key `{key}`"
            )));
        }
        let value = py_strip(value);
        if value.is_empty() {
            data.insert(key.to_owned(), Value::Array(Vec::new()));
        } else {
            data.insert(key.to_owned(), parse_scalar(value)?);
        }
        current_key = Some(key.to_owned());
    }
    let mut body = lines[close_index + 1..].join("\n");
    if text.ends_with('\n') && !body.ends_with('\n') {
        body.push('\n');
    }
    Ok((data, body))
}

/// `first_h1`.
fn first_h1(body: &str) -> Option<String> {
    for line in py_splitlines(body) {
        let Some(rest) = line.strip_prefix('#') else {
            continue;
        };
        let total = rest.chars().count();
        let spaces = rest.chars().take_while(|c| py_isspace(*c)).count();
        if spaces == 0 {
            continue;
        }
        if spaces == total {
            if spaces >= 2 {
                return Some(String::new());
            }
            continue;
        }
        return Some(py_strip(rest).to_owned());
    }
    None
}

/// `as_string_list`.
fn as_string_list(value: Option<&Value>) -> Result<Vec<String>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                let text = py_str(item)?;
                if !py_strip(&text).is_empty() {
                    out.push(text);
                }
            }
            Ok(out)
        }
        Some(other) => {
            let text = py_str(other)?;
            if py_strip(&text).is_empty() {
                Ok(Vec::new())
            } else {
                Ok(vec![text])
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

/// `infer_type`.
pub fn infer_type(rel_path: &str, frontmatter: &Map<String, Value>) -> Result<String, OpsError> {
    let posix = rel_path.replace('\\', "/");
    let lower = posix.to_lowercase();
    let tags: Vec<String> = as_string_list(frontmatter.get("tags"))?
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect();
    let result = if posix == "CONTEXT-MAP.md" || posix.ends_with("/CONTEXT.md") {
        "Project"
    } else if lower.contains("/issues/") {
        "Issue"
    } else if lower.contains("/progress/") {
        "AgentRun"
    } else if lower.contains("/docs/adr/")
        || lower.starts_with("docs/adr/")
        || lower.contains("/decision/")
        || lower.contains("/decisions/")
        || lower.starts_with("decision/")
        || lower.starts_with("decisions/")
        || lower.ends_with("/decision.md")
        || lower == "decision.md"
    {
        "Decision"
    } else if lower.contains("/design/") {
        let status = match frontmatter.get("status") {
            Some(value) => py_str(value)?.to_lowercase(),
            None => String::new(),
        };
        if matches!(status.as_str(), "approved" | "adopted" | "done") {
            "Decision"
        } else {
            "Concept"
        }
    } else if lower.contains("/research/") || tags.iter().any(|tag| tag == "type/research") {
        "Reference"
    } else if lower.contains("runbook") || lower.contains("playbook") || lower.contains("skill") {
        "Playbook"
    } else {
        "Concept"
    };
    Ok(result.to_owned())
}

/// `normalize_status`.
pub fn normalize_status(value: &Value, okf_type: &str) -> Result<String, OpsError> {
    let text = if truthy(value) {
        py_str(value)?
    } else {
        String::new()
    };
    let status = py_strip(&text).to_lowercase().replace('-', "_");
    match status.as_str() {
        "ready" => return Ok("candidate".to_owned()),
        "approved" => return Ok("adopted".to_owned()),
        "draft_contract" => return Ok("draft".to_owned()),
        _ => {}
    }
    if !status.is_empty() {
        return Ok(status);
    }
    Ok(match okf_type {
        "Decision" => "adopted",
        "Project" => "active",
        _ => "draft",
    }
    .to_owned())
}

/// `slugify`.
pub fn slugify(value: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut last_dash = false;
    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            parts.push(c.to_ascii_lowercase().to_string());
            last_dash = false;
        } else if c == '/' || c == '\\' {
            if parts.last().is_some_and(|last| last != "--") {
                parts.push("--".to_owned());
            }
            last_dash = false;
        } else if matches!(c, '.' | '_' | '-') {
            parts.push(c.to_string());
            last_dash = false;
        } else if py_isspace(c) {
            if !last_dash {
                parts.push("-".to_owned());
                last_dash = true;
            }
        } else {
            parts.push(format!("u{:x}", c as u32));
            last_dash = false;
        }
    }
    let joined = parts.concat();
    let trimmed = joined.trim_matches(|c| matches!(c, '-' | '.' | '_'));
    // `re.sub(r"-+", "-", ...)` then `re.sub(r"(?:--)+", "--", ...)`.
    let mut collapsed = String::new();
    let mut previous_dash = false;
    for c in trimmed.chars() {
        if c == '-' {
            if !previous_dash {
                collapsed.push(c);
            }
            previous_dash = true;
        } else {
            collapsed.push(c);
            previous_dash = false;
        }
    }
    if collapsed.is_empty() {
        "note".to_owned()
    } else {
        collapsed
    }
}

fn output_rel_for(okf_type: &str, rel_path: &str) -> Result<String, OpsError> {
    let stem = slugify(&posix_without_suffix(rel_path)?);
    Ok(format!("types/{okf_type}/{stem}.md"))
}

/// `source_is_important_issue`.
pub fn source_is_important_issue(frontmatter: &Map<String, Value>, status: &str) -> bool {
    const KEYS: [&str; 5] = [
        "ready_for_multica",
        "multica_issue",
        "pr_required",
        "source_prd",
        "blocked_by",
    ];
    if KEYS.iter().any(|key| frontmatter.contains_key(*key)) {
        return true;
    }
    matches!(
        status,
        "candidate" | "imported" | "in_progress" | "in_review" | "done" | "blocked" | "adopted"
    )
}

fn optional_text(metadata: &Value, name: &str) -> Option<String> {
    metadata
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn text_list(metadata: &Value, name: &str) -> Vec<String> {
    metadata
        .get(name)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `note_from_text`: the pure part of `note_from_path`.
pub fn note_from_text(
    contract: &Contract,
    rel_path: &str,
    text: &str,
) -> Result<SourceNote, OpsError> {
    if let Some(pattern) = is_excluded(contract, rel_path) {
        return Err(failed(format!(
            "excluded path rejected: {rel_path} matches {pattern}"
        )));
    }
    if !is_allowed(contract, rel_path) {
        return Err(failed(format!(
            "path is outside OKF PoC allowlist: {rel_path}"
        )));
    }
    let raw_bytes = text.as_bytes();
    let decoded = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (frontmatter, body) = parse_frontmatter(decoded, rel_path)?;
    let okf_type = infer_type(rel_path, &frontmatter)?;
    let title = match frontmatter.get("title") {
        Some(value) if truthy(value) => py_str(value)?,
        _ => match first_h1(&body).filter(|heading| !heading.is_empty()) {
            Some(heading) => heading,
            None => windows_stem(rel_path),
        },
    };
    let title = py_strip(&title).to_owned();
    let mut status =
        normalize_status(frontmatter.get("status").unwrap_or(&Value::Null), &okf_type)?;
    let mut record_status = None;
    let mut decision_kind = None;
    let mut recorded_by = None;
    let mut review_status = None;
    let mut adoption_mode = None;
    let mut impact = None;
    let mut source_refs = Vec::new();
    let mut supersedes = Vec::new();
    if okf_type == "Decision" {
        let metadata = decision_contract::handle(json!({
            "op": "normalize_decision_metadata",
            "frontmatter": Value::Object(frontmatter.clone()),
        }))
        .map_err(|err| match err.kind {
            ErrorKind::Failed => failed(format!(
                "invalid Decision Record metadata in {rel_path}: {}",
                err.message
            )),
            ErrorKind::InvalidRequest => err,
        })?;
        record_status = optional_text(&metadata, "decision_status");
        decision_kind = optional_text(&metadata, "decision_kind");
        recorded_by = optional_text(&metadata, "recorded_by");
        review_status = optional_text(&metadata, "review_status");
        adoption_mode = optional_text(&metadata, "adoption_mode");
        impact = optional_text(&metadata, "impact");
        source_refs = text_list(&metadata, "source_refs");
        supersedes = text_list(&metadata, "supersedes");
        if let Some(value) = &record_status {
            status.clone_from(value);
        }
    }
    let tags = as_string_list(frontmatter.get("tags"))?;
    let stem = posix_without_suffix(rel_path)?;
    let okf_id = format!("{}--{}", okf_type.to_lowercase(), slugify(&stem));
    let output_rel = output_rel_for(&okf_type, rel_path)?;
    Ok(SourceNote {
        rel_path: rel_path.to_owned(),
        text: decoded.to_owned(),
        frontmatter,
        body,
        okf_type,
        title,
        status,
        record_status,
        decision_kind,
        recorded_by,
        review_status,
        adoption_mode,
        impact,
        source_refs,
        supersedes,
        tags,
        source_hash: sha256_bytes(raw_bytes),
        okf_id,
        output_rel,
    })
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

struct LinkMaps {
    by_path: BTreeMap<String, usize>,
    by_stem: BTreeMap<String, usize>,
}

fn build_link_maps(sources: &[SourceNote]) -> LinkMaps {
    let mut by_path = BTreeMap::new();
    let mut candidates: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, source) in sources.iter().enumerate() {
        let path_key = posix_without_suffix(&source.rel_path)
            .unwrap_or_default()
            .to_lowercase();
        by_path.insert(path_key, index);
        candidates
            .entry(posix_stem(&source.rel_path).to_lowercase())
            .or_default()
            .push(index);
    }
    let by_stem = candidates
        .into_iter()
        .filter(|(_, values)| values.len() == 1)
        .map(|(key, values)| (key, values[0]))
        .collect();
    LinkMaps { by_path, by_stem }
}

/// `heading_anchor`.
pub fn heading_anchor(heading: &str) -> String {
    let lowered = py_strip(heading).to_lowercase();
    let mut dashed = String::new();
    let mut in_space = false;
    for c in lowered.chars() {
        if py_isspace(c) {
            if !in_space {
                dashed.push('-');
            }
            in_space = true;
        } else {
            dashed.push(c);
            in_space = false;
        }
    }
    dashed
        .chars()
        .filter(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || *c == '-'
                || ('\u{80}'..='\u{ffff}').contains(c)
        })
        .collect()
}

fn escape_label(label: &str) -> String {
    label.replace('[', "\\[").replace(']', "\\]")
}

/// `markdown_rel_link`.
pub fn markdown_rel_link(
    from_output_rel: &str,
    to_output_rel: &str,
    heading: Option<&str>,
) -> String {
    let from_normalized = posix_normalize(from_output_rel);
    let from_parent = match from_normalized.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => parent.to_owned(),
        Some(_) => "/".to_owned(),
        None => ".".to_owned(),
    };
    let components = |path: &str| -> Vec<String> {
        path.split(['/', '\\'])
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_owned)
            .collect()
    };
    let start = components(&from_parent);
    let target = components(to_output_rel);
    let common = start
        .iter()
        .zip(target.iter())
        .take_while(|(left, right)| left.to_lowercase() == right.to_lowercase())
        .count();
    let mut rel: Vec<String> = vec!["..".to_owned(); start.len() - common];
    rel.extend(target[common..].iter().cloned());
    let rel = if rel.is_empty() {
        ".".to_owned()
    } else {
        rel.join("/")
    };
    let mut encoded = rel.split('/').map(quote).collect::<Vec<_>>().join("/");
    if let Some(heading) = heading.filter(|heading| !heading.is_empty()) {
        encoded.push('#');
        encoded.push_str(&quote(&heading_anchor(heading)));
    }
    encoded
}

fn convert_wikilinks(
    source: &SourceNote,
    sources: &[SourceNote],
    maps: &LinkMaps,
) -> Result<(String, Vec<Link>), OpsError> {
    let chars: Vec<char> = source.body.chars().collect();
    let n = chars.len();
    let mut links = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        if chars[i] == '[' && i + 1 < n && chars[i + 1] == '[' {
            let mut j = i + 2;
            while j < n && chars[j] != ']' && chars[j] != '\n' {
                j += 1;
            }
            if j > i + 2 && j + 1 < n && chars[j] == ']' && chars[j + 1] == ']' {
                let group: String = chars[i + 2..j].iter().collect();
                out.push_str(&replace_wikilink(
                    &group, source, sources, maps, &mut links,
                )?);
                i = j + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok((out, links))
}

fn replace_wikilink(
    group: &str,
    source: &SourceNote,
    sources: &[SourceNote],
    maps: &LinkMaps,
    links: &mut Vec<Link>,
) -> Result<String, OpsError> {
    let raw = py_strip(group);
    let (target_part, alias) = match raw.split_once('|') {
        Some((target, alias)) => (target, alias),
        None => (raw, ""),
    };
    let target_part = py_strip(target_part);
    let alias = py_strip(alias);
    let (path_part, heading) = match target_part.split_once('#') {
        Some((path, heading)) => (path, heading),
        None => (target_part, ""),
    };
    let heading = Some(py_strip(heading)).filter(|heading| !heading.is_empty());
    let stem = posix_stem(path_part);
    let label = if !alias.is_empty() {
        alias.to_owned()
    } else if let Some(heading) = heading {
        heading.to_owned()
    } else if !stem.is_empty() {
        stem.clone()
    } else {
        target_part.to_owned()
    };
    if path_part.is_empty() {
        links.push(Link {
            target: source.output_rel.clone(),
            label: label.clone(),
            source: raw.to_owned(),
        });
        let anchor = heading_anchor(heading.unwrap_or(&label));
        return Ok(format!("[{}](#{})", escape_label(&label), quote(&anchor)));
    }
    let normalized_path = posix_without_suffix(path_part)?.to_lowercase();
    let target = match maps.by_path.get(&normalized_path) {
        Some(index) => Some(*index),
        None => maps.by_stem.get(&stem.to_lowercase()).copied(),
    };
    let Some(target) = target else {
        return Ok(escape_label(&label));
    };
    let target = &sources[target];
    let rel_link = markdown_rel_link(&source.output_rel, &target.output_rel, heading);
    links.push(Link {
        target: target.output_rel.clone(),
        label: label.clone(),
        source: raw.to_owned(),
    });
    Ok(format!("[{}]({rel_link})", escape_label(&label)))
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// `yaml_quote`.
pub fn yaml_quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// `yaml_list`.
pub fn yaml_list(items: &[String], indent: &str) -> Vec<String> {
    if items.is_empty() {
        return vec![format!("{indent}[]")];
    }
    items
        .iter()
        .map(|item| format!("{indent}- {}", yaml_quote(item)))
        .collect()
}

fn non_empty(value: Option<&String>) -> Option<&String> {
    value.filter(|text| !text.is_empty())
}

/// `render_exported_note`.
pub fn render_exported_note(note: &ExportedNote, generated_at: &str) -> String {
    let source = &note.source;
    let mut lines: Vec<String> = vec![
        "---".to_owned(),
        format!("okf_id: {}", yaml_quote(&source.okf_id)),
        format!("type: {}", yaml_quote(&source.okf_type)),
        format!("title: {}", yaml_quote(&source.title)),
        format!("source_path: {}", yaml_quote(&source.rel_path)),
        format!("source_hash: {}", yaml_quote(&source.source_hash)),
        format!("content_hash: {}", yaml_quote(&note.content_hash)),
        "sources:".to_owned(),
        format!("  - source_path: {}", yaml_quote(&source.rel_path)),
        format!("    source_hash: {}", yaml_quote(&source.source_hash)),
        "generated:".to_owned(),
        format!("  exporter: {}", yaml_quote(EXPORTER_NAME)),
        format!("  version: {}", yaml_quote(EXPORTER_VERSION)),
        format!("  generated_at: {}", yaml_quote(generated_at)),
        "verified:".to_owned(),
        "  status: unverified".to_owned(),
        format!("status: {}", yaml_quote(&source.status)),
        "stale_after: null".to_owned(),
    ];
    if let Some(record_status) = &source.record_status {
        let human = "human".to_owned();
        lines.push(format!("record_status: {}", yaml_quote(record_status)));
        lines.push(format!("decision_status: {}", yaml_quote(record_status)));
        lines.push(format!(
            "recorded_by: {}",
            yaml_quote(non_empty(source.recorded_by.as_ref()).unwrap_or(&human))
        ));
        lines.push(format!(
            "review_status: {}",
            yaml_quote(non_empty(source.review_status.as_ref()).map_or("reviewed", String::as_str))
        ));
        lines.push(format!(
            "adoption_mode: {}",
            yaml_quote(non_empty(source.adoption_mode.as_ref()).unwrap_or(&human))
        ));
        lines.push(format!(
            "impact: {}",
            yaml_quote(non_empty(source.impact.as_ref()).map_or("normal", String::as_str))
        ));
        lines.push(match non_empty(source.decision_kind.as_ref()) {
            Some(kind) => format!("decision_kind: {}", yaml_quote(kind)),
            None => "decision_kind: null".to_owned(),
        });
        if source.source_refs.is_empty() {
            lines.push("source_refs: []".to_owned());
        } else {
            lines.push("source_refs:".to_owned());
            lines.extend(yaml_list(&source.source_refs, "  "));
        }
        if source.supersedes.is_empty() {
            lines.push("supersedes: []".to_owned());
        } else {
            lines.push("supersedes:".to_owned());
            lines.extend(yaml_list(&source.supersedes, "  "));
        }
    }
    if source.tags.is_empty() {
        lines.push("tags: []".to_owned());
    } else {
        lines.push("tags:".to_owned());
        lines.extend(yaml_list(&source.tags, "  "));
    }
    if note.links.is_empty() {
        lines.push("links: []".to_owned());
    } else {
        lines.push("links:".to_owned());
        for link in &note.links {
            lines.push(format!("  - target: {}", yaml_quote(&link.target)));
            lines.push(format!("    label: {}", yaml_quote(&link.label)));
            lines.push(format!("    source: {}", yaml_quote(&link.source)));
        }
    }
    lines.extend([
        "---".to_owned(),
        String::new(),
        format!("# {}", source.title),
        String::new(),
        format!("> Source: `{}`", source.rel_path),
        format!("> Source hash: `{}`", source.source_hash),
        String::new(),
        note.converted_body.trim_end_matches('\n').to_owned(),
        String::new(),
    ]);
    lines.join("\n")
}

/// `render_index`.
pub fn render_index(exported: &[ExportedNote], generated_at: &str, contract: &Contract) -> String {
    let mut by_type: BTreeMap<&str, Vec<&ExportedNote>> = BTreeMap::new();
    for note in exported {
        by_type
            .entry(note.source.okf_type.as_str())
            .or_default()
            .push(note);
    }
    let mut lines: Vec<String> = vec![
        "---".to_owned(),
        format!("schema_version: {}", yaml_quote(&contract.schema_version)),
        format!("exporter_version: {}", yaml_quote(EXPORTER_VERSION)),
        format!("generated_at: {}", yaml_quote(generated_at)),
        format!("source_count: {}", exported.len()),
        "---".to_owned(),
        String::new(),
        "# OKF PoC bundle index".to_owned(),
        String::new(),
        "This is a deterministic derived bundle. Do not edit source vault notes from this output."
            .to_owned(),
        String::new(),
    ];
    for (okf_type, mut notes) in by_type {
        lines.push(format!("## {okf_type}"));
        lines.push(String::new());
        notes.sort_by(|left, right| left.source.rel_path.cmp(&right.source.rel_path));
        for note in notes {
            let link = markdown_rel_link("index.md", &note.source.output_rel, None);
            lines.push(format!(
                "- [{}]({link}) \u{2014} `{}`",
                note.source.title, note.source.rel_path
            ));
        }
        lines.push(String::new());
    }
    format!("{}\n", py_rstrip(&lines.join("\n")))
}

/// `render_log`.
pub fn render_log(exported: &[ExportedNote], generated_at: &str, contract: &Contract) -> String {
    let mut lines: Vec<String> = vec![
        "---".to_owned(),
        format!("schema_version: {}", yaml_quote(&contract.schema_version)),
        format!("exporter_version: {}", yaml_quote(EXPORTER_VERSION)),
        format!("generated_at: {}", yaml_quote(generated_at)),
        format!("source_count: {}", exported.len()),
        "---".to_owned(),
        String::new(),
        "# OKF PoC export log".to_owned(),
        String::new(),
        "Generated timestamp is intentionally isolated in `generated_at` fields so normalized bundle hashes remain repeatable."
            .to_owned(),
        String::new(),
        "## Sources".to_owned(),
        String::new(),
    ];
    let mut sorted: Vec<&ExportedNote> = exported.iter().collect();
    sorted.sort_by(|left, right| left.source.rel_path.cmp(&right.source.rel_path));
    for note in sorted {
        lines.push(format!(
            "- `{}` \u{2014} `{}` \u{2192} `{}`",
            note.source.rel_path, note.source.source_hash, note.source.output_rel
        ));
    }
    lines.push(String::new());
    lines.push("## Allowlist contract".to_owned());
    lines.push(String::new());
    lines.push(format!("- schema_version: `{}`", contract.schema_version));
    lines.push(format!("- include_globs: {}", contract.include_globs.len()));
    lines.push(format!("- exclude_globs: {}", contract.exclude_globs.len()));
    format!("{}\n", py_rstrip(&lines.join("\n")))
}

// ---------------------------------------------------------------------------
// Bundle hash
// ---------------------------------------------------------------------------

/// `normalize_bundle_file`.
pub fn normalize_bundle_file(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in py_splitlines(&normalize_newlines(text)) {
        let rest = py_lstrip(line);
        let prefix = &line[..line.len() - rest.len()];
        match rest.strip_prefix("generated_at:") {
            // `generated_at:\s*.+$` needs at least one character after the key.
            Some(after) if !after.is_empty() => {
                lines.push(format!("{prefix}generated_at: <normalized>"));
            }
            _ => lines.push(line.to_owned()),
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// `normalized_bundle_hash` over rendered files keyed by relative path.
pub fn normalized_bundle_hash(files: &BTreeMap<String, String>) -> String {
    let mut digest = Sha256::new();
    for (rel, text) in files {
        digest.update(rel.as_bytes());
        digest.update([0u8]);
        digest.update(normalize_bundle_file(text).as_bytes());
        digest.update([0u8]);
    }
    format!("sha256:{}", hex::encode(digest.finalize()))
}

// ---------------------------------------------------------------------------
// plan_bundle
// ---------------------------------------------------------------------------

fn build_notes(
    contract: &Contract,
    inputs: &[SourceInput],
    filter_unimportant_issues: bool,
) -> Result<Vec<SourceNote>, OpsError> {
    // `sorted(set(rel_paths))`: the first supplied text wins for a duplicate.
    let mut unique: BTreeMap<&str, &str> = BTreeMap::new();
    for input in inputs {
        unique.entry(&input.rel_path).or_insert(&input.text);
    }
    let mut notes = Vec::new();
    for (rel_path, text) in unique {
        notes.push(note_from_text(contract, rel_path, text)?);
    }
    if filter_unimportant_issues {
        notes.retain(|note| {
            !(note.rel_path.to_lowercase().contains("/issues/")
                && !source_is_important_issue(&note.frontmatter, &note.status))
        });
    }
    if notes.is_empty() {
        return Err(failed("no source notes selected for OKF export"));
    }
    Ok(notes)
}

/// `plan_bundle`: the pure core of `export_bundle`.
pub fn plan_bundle(
    contract: &Contract,
    inputs: &[SourceInput],
    generated_at: &str,
    filter_unimportant_issues: bool,
) -> Result<Value, OpsError> {
    let sources = build_notes(contract, inputs, filter_unimportant_issues)?;
    let maps = build_link_maps(&sources);
    let mut exported = Vec::new();
    for source in &sources {
        let (converted_body, links) = convert_wikilinks(source, &sources, &maps)?;
        let content_hash = sha256_bytes(converted_body.as_bytes());
        exported.push(ExportedNote {
            source: source.clone(),
            converted_body,
            content_hash,
            links,
        });
    }

    let mut by_output: Vec<&ExportedNote> = exported.iter().collect();
    by_output.sort_by(|left, right| left.source.output_rel.cmp(&right.source.output_rel));
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut files_written: Vec<String> = Vec::new();
    for note in by_output {
        files.insert(
            note.source.output_rel.clone(),
            render_exported_note(note, generated_at),
        );
        files_written.push(note.source.output_rel.clone());
    }
    files.insert(
        "index.md".to_owned(),
        render_index(&exported, generated_at, contract),
    );
    files.insert(
        "log.md".to_owned(),
        render_log(&exported, generated_at, contract),
    );
    files_written.extend(["index.md".to_owned(), "log.md".to_owned()]);
    files_written.sort();
    let bundle_hash = normalized_bundle_hash(&files);
    Ok(json!({
        "source_count": exported.len(),
        "files": files,
        "files_written": files_written,
        "normalized_bundle_hash": bundle_hash,
    }))
}
