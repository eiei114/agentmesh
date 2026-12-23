//! OKF PoC explicit graph importer core (unstable).
//!
//! This crate ports the deterministic core of `okf_poc_graph_importer.py`:
//! frontmatter parsing, bundle link resolution, index/frontmatter/Markdown
//! edge extraction, edge ids, dedupe and safety checks, the bundle hash, the
//! normalized graph hashes and `graph_payload`. Python remains authoritative
//! until a separate owner decision switches a controller.
//!
//! The crate is pure: no filesystem, clock, process, network or Multica
//! access. The vault wrapper reads the bundle and source notes into the
//! request as file maps. QMD discovery, retrieval evaluation, report
//! rendering, JSON file writes and the CLI stay in Python.
//!
//! Boundaries that differ from the Python module on purpose:
//!
//! - Paths are POSIX and lexical. `resolve_bundle_link` judges escape from the
//!   bundle root without touching a disk, so symlinks and a `..` that leaves
//!   and re-enters the root through a directory of the same name are not
//!   followed. A backslash is an ordinary character, an absolute `href` never
//!   resolves, and file maps are keyed by normalized POSIX paths whose case
//!   matches what the wrapper wrote.
//! - `bundle_hash` orders files by path components (Python `Path` ordering),
//!   not by the joined string: `a/b.md` sorts before `a.md`.
//! - Source files are found by the lexical form of the concept's
//!   `source_path`: `.` and empty segments drop out and `..` pops. An absolute
//!   path or one that leaves the root is never found (`missing_source`).
//! - Python `str()` of a YAML-subset value that is not text is reproduced for
//!   text, integers, booleans, `null`, lists and maps (the Python repr of
//!   text uses `\x..`/`\u....` for control and common invisible characters).
//!   A float outside the plain decimal range is `invalid_request`.
//! - Where Python would raise a non-contract exception (a file named by the
//!   index that the request does not supply, a malformed node or edge object)
//!   the request is refused as `invalid_request`.
//! - Hashed payloads should hold strings, booleans, `null` and integers plus
//!   the `1.0` edge confidence. Exponent floats serialize differently from
//!   Python's `repr`.

use std::collections::BTreeMap;

use agentmesh_ops_kit::{ErrorKind, OpsError};
use agentmesh_ops_okf_artifact_contract as artifact;
use agentmesh_ops_okf_decision_contract as decision;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `IMPORTER_NAME`.
pub const IMPORTER_NAME: &str = "okf-poc-graph-importer";
/// `IMPORTER_VERSION`.
pub const IMPORTER_VERSION: &str = "okf-poc-graph-importer.v2";
/// `GRAPH_SCHEMA_VERSION`.
pub const GRAPH_SCHEMA_VERSION: &str = "okf-derived-graph.v1";
/// `EVALUATION_SCHEMA_VERSION`.
pub const EVALUATION_SCHEMA_VERSION: &str = "okf-hybrid-evaluation.v1";
/// `DEFAULT_CONTRACT`.
pub const DEFAULT_CONTRACT: &str =
    "4_Project/Multica-Agent-Strategy/Research/okf-poc-schema-and-evaluation-set-v1.md";
/// `DEFAULT_BUNDLE`.
pub const DEFAULT_BUNDLE: &str = "4_Project/Multica-Agent-Strategy/Data/okf-poc-sample-bundle";
/// `DEFAULT_GRAPH_OUTPUT`.
pub const DEFAULT_GRAPH_OUTPUT: &str =
    "4_Project/Multica-Agent-Strategy/Data/okf-poc-derived-graph.json";
/// `DEFAULT_REPORT_OUTPUT`.
pub const DEFAULT_REPORT_OUTPUT: &str =
    "4_Project/Multica-Agent-Strategy/Data/okf-poc-hybrid-evaluation-report.md";

/// `RELATION_TYPES`.
pub const RELATION_TYPES: [&str; 15] = [
    "references",
    "derived_from",
    "documents",
    "decides",
    "implements",
    "depends_on",
    "blocked_by",
    "unblocks",
    "supersedes",
    "contradicts",
    "verifies",
    "produced_by",
    "owns",
    "has_status",
    "related_candidate",
];

/// `CANDIDATE_RELATION_POLICY`.
#[must_use]
pub fn candidate_relation_policy() -> Value {
    json!({
        "embedding_candidate": {
            "canonical_write_allowed": false,
            "may_be_displayed": true,
            "may_affect_ranking": false,
            "accepted_without_human_review": false,
        },
        "llm_candidate": {
            "canonical_write_allowed": false,
            "may_be_displayed": true,
            "may_affect_ranking": false,
            "accepted_without_human_review": false,
        },
        "explicit": {
            "canonical_write_allowed": false,
            "may_be_displayed": true,
            "may_affect_ranking": true,
            "review_status_default": "accepted",
        },
    })
}

type Files = BTreeMap<String, String>;

fn bad(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

fn fail<T>(message: impl Into<String>) -> Result<T, OpsError> {
    Err(OpsError::failed(message))
}

// --- Python value helpers ---------------------------------------------------

/// Python `str.isspace` (also the `\s` class of `re` for text).
fn py_is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

fn py_float(value: f64) -> Result<String, OpsError> {
    let magnitude = value.abs();
    if value.is_finite() && (magnitude == 0.0 || (1e-4..1e16).contains(&magnitude)) {
        Ok(format!("{value:?}"))
    } else {
        Err(bad(
            "unsupported value: float outside the plain decimal range",
        ))
    }
}

fn py_nonprintable(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(
            c,
            '\u{ad}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
        )
}

/// Python `repr` of a text value.
fn py_repr_text(text: &str) -> String {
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
            c if py_nonprintable(c) => {
                let code = u32::from(c);
                if code < 0x100 {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x1_0000 {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_repr(value: &Value) -> Result<String, OpsError> {
    Ok(match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                number.to_string()
            } else {
                py_float(number.as_f64().unwrap_or(f64::NAN))?
            }
        }
        Value::String(text) => py_repr_text(text),
        Value::Array(items) => {
            let parts: Result<Vec<String>, OpsError> = items.iter().map(py_repr).collect();
            format!("[{}]", parts?.join(", "))
        }
        Value::Object(map) => {
            let mut parts = Vec::new();
            for (key, child) in map {
                parts.push(format!("{}: {}", py_repr_text(key), py_repr(child)?));
            }
            format!("{{{}}}", parts.join(", "))
        }
    })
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
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `str.splitlines()`.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let terminator = matches!(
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
        );
        if !terminator {
            continue;
        }
        lines.push(&text[start..index]);
        start = index + c.len_utf8();
        if c == '\r' {
            if let Some(&(next, '\n')) = chars.peek() {
                chars.next();
                start = next + 1;
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `okf_exporter.normalize_newlines`; also what `Path.read_text` does.
fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `sha256_bytes`.
#[must_use]
pub fn sha256_bytes(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

/// `urllib.parse.unquote`.
fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hi = (bytes[index + 1] as char).to_digit(16);
            let lo = (bytes[index + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(u8::try_from(hi * 16 + lo).unwrap_or(0));
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --- Data shapes ------------------------------------------------------------

/// `Node` (field order and defaults as the Python dataclass).
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: String,
    pub node_type: String,
    pub title: String,
    pub bundle_path: String,
    pub source_path: String,
    pub source_hash: String,
    pub content_hash: Option<String>,
    pub status: Option<String>,
    pub record_status: Option<String>,
    pub decision_kind: Option<String>,
    pub recorded_by: Option<String>,
    pub review_status: Option<String>,
    pub adoption_mode: Option<String>,
    pub impact: Option<String>,
    pub supersedes: Vec<String>,
}

fn opt_value(text: &Option<String>) -> Value {
    text.as_ref().map_or(Value::Null, |text| json!(text))
}

impl Node {
    fn new(id: &str, node_type: &str, title: &str, bundle_path: &str, source_path: &str) -> Self {
        Self {
            id: id.to_owned(),
            node_type: node_type.to_owned(),
            title: title.to_owned(),
            bundle_path: bundle_path.to_owned(),
            source_path: source_path.to_owned(),
            source_hash: String::new(),
            content_hash: None,
            status: None,
            record_status: None,
            decision_kind: None,
            recorded_by: None,
            review_status: None,
            adoption_mode: None,
            impact: None,
            supersedes: Vec::new(),
        }
    }

    /// `dataclass_dict(node)`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "type": self.node_type,
            "title": self.title,
            "bundle_path": self.bundle_path,
            "source_path": self.source_path,
            "source_hash": self.source_hash,
            "content_hash": opt_value(&self.content_hash),
            "status": opt_value(&self.status),
            "record_status": opt_value(&self.record_status),
            "decision_kind": opt_value(&self.decision_kind),
            "recorded_by": opt_value(&self.recorded_by),
            "review_status": opt_value(&self.review_status),
            "adoption_mode": opt_value(&self.adoption_mode),
            "impact": opt_value(&self.impact),
            "supersedes": self.supersedes,
        })
    }

    fn from_value(value: &Value) -> Result<Self, OpsError> {
        let Value::Object(map) = value else {
            return Err(bad("a node must be an object"));
        };
        let req = |name: &str| -> Result<String, OpsError> {
            map.get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("node.{name} must be a string")))
        };
        let opt = |name: &str| -> Result<Option<String>, OpsError> {
            match map.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(bad(format!("node.{name} must be a string or null"))),
            }
        };
        let supersedes = match map.get("supersedes") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| bad("node.supersedes must hold strings"))
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err(bad("node.supersedes must be a list")),
        };
        Ok(Self {
            id: req("id")?,
            node_type: req("type")?,
            title: req("title")?,
            bundle_path: req("bundle_path")?,
            source_path: req("source_path")?,
            source_hash: req("source_hash")?,
            content_hash: opt("content_hash")?,
            status: opt("status")?,
            record_status: opt("record_status")?,
            decision_kind: opt("decision_kind")?,
            recorded_by: opt("recorded_by")?,
            review_status: opt("review_status")?,
            adoption_mode: opt("adoption_mode")?,
            impact: opt("impact")?,
            supersedes,
        })
    }
}

/// `Edge`.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub edge_id: String,
    pub from_id: String,
    pub to_id: String,
    pub relation_type: String,
    pub source_path: String,
    pub source_hash: String,
    pub evidence_anchor: Option<String>,
    pub generated_at: String,
    /// A JSON number, kept as supplied so `1.0` stays a float.
    pub confidence: Value,
    pub origin: String,
    pub review_status: String,
    pub extractor: String,
}

impl Edge {
    /// `dataclass_dict(edge)`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "edge_id": self.edge_id,
            "from_id": self.from_id,
            "to_id": self.to_id,
            "relation_type": self.relation_type,
            "source_path": self.source_path,
            "source_hash": self.source_hash,
            "evidence_anchor": opt_value(&self.evidence_anchor),
            "generated_at": self.generated_at,
            "confidence": self.confidence,
            "origin": self.origin,
            "review_status": self.review_status,
            "extractor": self.extractor,
        })
    }

    fn from_value(value: &Value) -> Result<Self, OpsError> {
        let Value::Object(map) = value else {
            return Err(bad("an edge must be an object"));
        };
        let req = |name: &str| -> Result<String, OpsError> {
            map.get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| bad(format!("edge.{name} must be a string")))
        };
        let evidence_anchor = match map.get("evidence_anchor") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(bad("edge.evidence_anchor must be a string or null")),
        };
        let confidence = match map.get("confidence") {
            Some(number @ Value::Number(_)) => number.clone(),
            _ => return Err(bad("edge.confidence must be a number")),
        };
        Ok(Self {
            edge_id: req("edge_id")?,
            from_id: req("from_id")?,
            to_id: req("to_id")?,
            relation_type: req("relation_type")?,
            source_path: req("source_path")?,
            source_hash: req("source_hash")?,
            evidence_anchor,
            generated_at: req("generated_at")?,
            confidence,
            origin: req("origin")?,
            review_status: req("review_status")?,
            extractor: req("extractor")?,
        })
    }
}

/// `WarningRecord`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WarningRecord {
    pub code: String,
    pub message: String,
    pub bundle_path: Option<String>,
    pub source_path: Option<String>,
    pub expected_hash: Option<String>,
    pub actual_hash: Option<String>,
}

impl WarningRecord {
    fn new(code: &str, message: String, bundle_path: &str, source_path: &str) -> Self {
        Self {
            code: code.to_owned(),
            message,
            bundle_path: Some(bundle_path.to_owned()),
            source_path: Some(source_path.to_owned()),
            expected_hash: None,
            actual_hash: None,
        }
    }

    /// `dataclass_dict(warning)`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
            "bundle_path": opt_value(&self.bundle_path),
            "source_path": opt_value(&self.source_path),
            "expected_hash": opt_value(&self.expected_hash),
            "actual_hash": opt_value(&self.actual_hash),
        })
    }
}

// --- Frontmatter ------------------------------------------------------------

/// `yaml_unquote`.
#[must_use]
pub fn yaml_unquote(value: &str) -> String {
    let value = py_strip(value);
    if value.is_empty() || value == "[]" {
        return String::new();
    }
    let quoted = (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''));
    if quoted {
        let inner = if value.len() >= 2 {
            &value[1..value.len() - 1]
        } else {
            ""
        };
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        value.to_owned()
    }
}

/// `split_frontmatter`: the frontmatter text and the body.
pub fn split_frontmatter(text: &str, rel_path: &str) -> Result<(String, String), OpsError> {
    let normalized = normalize_newlines(text);
    if !normalized.starts_with("---\n") {
        return fail(format!("concept file has no frontmatter: {rel_path}"));
    }
    let lines: Vec<&str> = normalized.split('\n').collect();
    let close_index = (1..lines.len()).find(|&index| py_strip(lines[index]) == "---");
    let Some(close_index) = close_index else {
        return fail(format!("malformed concept frontmatter: {rel_path}"));
    };
    Ok((
        lines[1..close_index].join("\n"),
        lines[close_index + 1..].join("\n"),
    ))
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    line.split_once(':')
}

/// `parse_nested_block`.
fn parse_nested_block(lines: &[&str]) -> Value {
    if lines.is_empty() {
        return json!([]);
    }
    if lines.iter().any(|line| py_strip(line).starts_with("- ")) {
        let mut items: Vec<Value> = Vec::new();
        let mut current: Option<Map<String, Value>> = None;
        for line in lines {
            let stripped = py_strip(line);
            if let Some(after_dash) = stripped.strip_prefix("- ") {
                if let Some(done) = current.take() {
                    items.push(Value::Object(done));
                }
                let mut item = Map::new();
                let rest = py_strip(after_dash);
                if !rest.is_empty() && rest.contains(':') {
                    if let Some((key, value)) = split_key_value(rest) {
                        item.insert(py_strip(key).to_owned(), json!(yaml_unquote(value)));
                    }
                } else if !rest.is_empty() {
                    item.insert("value".to_owned(), json!(yaml_unquote(rest)));
                }
                current = Some(item);
            } else if let Some(item) = current.as_mut() {
                if let Some((key, value)) = split_key_value(stripped) {
                    item.insert(py_strip(key).to_owned(), json!(yaml_unquote(value)));
                }
            }
        }
        if let Some(done) = current {
            items.push(Value::Object(done));
        }
        return Value::Array(items);
    }
    let mut mapping = Map::new();
    for line in lines {
        if let Some((key, value)) = split_key_value(py_strip(line)) {
            mapping.insert(py_strip(key).to_owned(), json!(yaml_unquote(value)));
        }
    }
    Value::Object(mapping)
}

/// `parse_frontmatter_block`: the exporter YAML subset.
#[must_use]
pub fn parse_frontmatter_block(frontmatter: &str) -> Map<String, Value> {
    let lines = py_splitlines(frontmatter);
    let mut data = Map::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if py_strip(line).is_empty() || line.starts_with([' ', '\t']) {
            index += 1;
            continue;
        }
        let Some((key, value)) = split_key_value(line) else {
            index += 1;
            continue;
        };
        let key = py_strip(key);
        let value = py_strip(value);
        if !value.is_empty() {
            let parsed = if value == "[]" {
                json!([])
            } else {
                json!(yaml_unquote(value))
            };
            data.insert(key.to_owned(), parsed);
            index += 1;
            continue;
        }
        let mut nested: Vec<&str> = Vec::new();
        index += 1;
        while index < lines.len()
            && (lines[index].starts_with("  ") || py_strip(lines[index]).is_empty())
        {
            if !py_strip(lines[index]).is_empty() {
                nested.push(lines[index]);
            }
            index += 1;
        }
        data.insert(key.to_owned(), parse_nested_block(&nested));
    }
    data
}

// --- Bundle paths and links -------------------------------------------------

fn path_segments(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect()
}

fn posix_join(segments: &[&str]) -> String {
    if segments.is_empty() {
        ".".to_owned()
    } else {
        segments.join("/")
    }
}

/// `normalize_bundle_rel`.
#[must_use]
pub fn normalize_bundle_rel(rel: &str) -> String {
    let replaced = rel.replace('\\', "/");
    let stripped = replaced.trim_start_matches(['.', '/']);
    posix_join(&path_segments(stripped))
}

/// `PurePosixPath(path).name`.
fn path_name(path: &str) -> &str {
    path_segments(path).last().copied().unwrap_or("")
}

/// `^[a-z][a-z0-9+.-]*:` on the lowercased text.
fn has_scheme(lowered: &str) -> bool {
    let mut chars = lowered.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_lowercase()) {
        return false;
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '.' | '-')) {
            return false;
        }
    }
    false
}

/// `resolve_bundle_link` (`safe_bundle_rel` folded in): the bundle-relative
/// path, or `None` for an ignored or escaping link.
#[must_use]
pub fn resolve_bundle_link(from_rel: &str, href: &str) -> Option<String> {
    let href = unquote(py_strip(href));
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if has_scheme(&href.to_lowercase()) {
        return None;
    }
    let href = href.split('#').next().unwrap_or("");
    let href = href.split('?').next().unwrap_or("");
    if href.is_empty() || href.starts_with('/') {
        return None;
    }
    let mut stack: Vec<&str> = path_segments(from_rel);
    stack.pop();
    for segment in href.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    Some(posix_join(&stack))
}

fn bundle_has(bundle_files: &Files, rel: &str) -> bool {
    if rel == "." || bundle_files.contains_key(rel) {
        return true;
    }
    let prefix = format!("{rel}/");
    bundle_files.keys().any(|key| key.starts_with(&prefix))
}

fn read_text(files: &Files, rel: &str) -> Result<String, OpsError> {
    files
        .get(rel)
        .map(|text| normalize_newlines(text))
        .ok_or_else(|| bad(format!("bundle_files does not supply {rel}")))
}

// --- Hand-written matchers for the importer's regular expressions -----------

/// Every match of `\[[^\]]+\]\(([^)]+\.md(?:#[^)]+)?)\)`: the captured href.
fn index_link_hrefs(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '[' {
            if let Some((href, end)) = match_link(&chars, index, true, false) {
                found.push(href);
                index = end;
                continue;
            }
        }
        index += 1;
    }
    found
}

/// Every match of `(?<!!)\[[^\]\n]+\]\(([^)]+)\)`: the captured href.
fn markdown_link_hrefs(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '[' && (index == 0 || chars[index - 1] != '!') {
            if let Some((href, end)) = match_link(&chars, index, false, true) {
                found.push(href);
                index = end;
                continue;
            }
        }
        index += 1;
    }
    found
}

/// A `[label](href)` link starting at `start`. `md_only` demands the index
/// regex's `.md(#anchor)?` ending; `no_newline_in_label` is the Markdown
/// regex's `[^\]\n]`.
fn match_link(
    chars: &[char],
    start: usize,
    md_only: bool,
    no_newline_in_label: bool,
) -> Option<(String, usize)> {
    let close = (start + 1..chars.len()).find(|&i| chars[i] == ']')?;
    if close == start + 1 {
        return None;
    }
    if no_newline_in_label && chars[start + 1..close].contains(&'\n') {
        return None;
    }
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let href_start = close + 2;
    let end = (href_start..chars.len()).find(|&i| chars[i] == ')')?;
    if end == href_start {
        return None;
    }
    let href = &chars[href_start..end];
    if md_only && !ends_with_markdown(href) {
        return None;
    }
    Some((href.iter().collect(), end + 1))
}

/// `[^)]+\.md(?:#[^)]+)?` over the whole captured text.
fn ends_with_markdown(href: &[char]) -> bool {
    (1..href.len()).any(|p| {
        href[p..].starts_with(&['.', 'm', 'd'])
            && (p + 3 == href.len() || (href[p + 3] == '#' && href.len() > p + 4))
    })
}

/// `re.match(r"^#{1,6}\s+(.+?)\s*$", line)`: the heading text.
fn heading_text(line: &str) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let hashes = chars.iter().take_while(|&&c| c == '#').count();
    if !(1..=6).contains(&hashes) || !chars.get(hashes).is_some_and(|&c| py_is_space(c)) {
        return None;
    }
    let rest = &chars[hashes..];
    let leading = rest.iter().take_while(|&&c| py_is_space(c)).count();
    let tail = &rest[leading..];
    if tail.is_empty() {
        // `\s+` gives one whitespace back so that `.+?` has a character.
        if leading < 2 {
            return None;
        }
        return Some(rest[leading - 1].to_string());
    }
    let end = tail.iter().rposition(|&c| !py_is_space(c))? + 1;
    Some(tail[..end].iter().collect())
}

// --- Index ------------------------------------------------------------------

/// `extract_index_concept_paths`.
pub fn extract_index_concept_paths(
    bundle_files: &Files,
) -> Result<(Vec<String>, Vec<WarningRecord>), OpsError> {
    if !bundle_files.contains_key("index.md") {
        return fail("OKF bundle index.md not found: index.md");
    }
    let text = read_text(bundle_files, "index.md")?;
    let mut concept_paths: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    for (offset, line) in py_splitlines(&text).into_iter().enumerate() {
        let line_no = offset + 1;
        for href in index_link_hrefs(line) {
            let Some(resolved) = resolve_bundle_link("index.md", &href) else {
                continue;
            };
            if !bundle_has(bundle_files, &resolved) {
                warnings.push(WarningRecord::new(
                    "missing_index_target",
                    format!("index.md line {line_no} points to missing concept file: {href}"),
                    &resolved,
                    "index.md",
                ));
                continue;
            }
            concept_paths.push(normalize_bundle_rel(&resolved));
        }
    }
    if concept_paths.is_empty() {
        return fail("OKF index.md did not contain any concept markdown links");
    }
    concept_paths.sort();
    concept_paths.dedup();
    Ok((concept_paths, warnings))
}

// --- Nodes ------------------------------------------------------------------

fn node_from_frontmatter(
    frontmatter: &Map<String, Value>,
    bundle_rel: &str,
) -> Result<Node, OpsError> {
    let required = ["okf_id", "type", "title", "source_path", "source_hash"];
    let missing: Vec<&str> = required
        .into_iter()
        .filter(|key| !frontmatter.get(*key).is_some_and(truthy))
        .collect();
    if !missing.is_empty() {
        let listed: Vec<String> = missing.iter().map(|key| format!("'{key}'")).collect();
        return fail(format!(
            "concept file missing required frontmatter fields [{}]: {bundle_rel}",
            listed.join(", ")
        ));
    }
    let text_of = |key: &str| py_str(&frontmatter[key]);
    let node_type = text_of("type")?;
    let optional = |key: &str| -> Result<Option<String>, OpsError> {
        match frontmatter.get(key) {
            Some(value) if truthy(value) => Ok(Some(py_str(value)?)),
            _ => Ok(None),
        }
    };
    let mut node = Node {
        id: text_of("okf_id")?,
        node_type: node_type.clone(),
        title: text_of("title")?,
        bundle_path: bundle_rel.to_owned(),
        source_path: text_of("source_path")?,
        source_hash: text_of("source_hash")?,
        content_hash: optional("content_hash")?,
        status: optional("status")?,
        ..Node::new("", "", "", "", "")
    };
    if node_type == "Decision" {
        let request = json!({
            "op": "normalize_decision_metadata",
            "frontmatter": Value::Object(frontmatter.clone()),
        });
        let metadata = match decision::handle(request) {
            Ok(metadata) => metadata,
            Err(err) if err.kind == ErrorKind::Failed => {
                return fail(format!(
                    "invalid Decision Record metadata in {bundle_rel}: {}",
                    err.message
                ));
            }
            Err(err) => return Err(err),
        };
        let field = |name: &str| -> Option<String> {
            metadata
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        node.record_status = field("decision_status");
        node.decision_kind = field("decision_kind");
        node.recorded_by = field("recorded_by");
        node.review_status = field("review_status");
        node.adoption_mode = field("adoption_mode");
        node.impact = field("impact");
        node.supersedes = metadata
            .get("supersedes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
    }
    Ok(node)
}

/// `node_from_concept`.
pub fn node_from_concept(bundle_files: &Files, bundle_rel: &str) -> Result<Node, OpsError> {
    let text = read_text(bundle_files, bundle_rel)?;
    let (frontmatter_text, _body) = split_frontmatter(&text, bundle_rel)?;
    let frontmatter = parse_frontmatter_block(&frontmatter_text);
    node_from_frontmatter(&frontmatter, bundle_rel)
}

/// Lexical stand-in for `root / source_path` on disk: `.` and empty segments
/// drop out and `..` pops. An absolute path, or one that leaves the root, is
/// never found.
fn source_key(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let mut stack: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    Some(stack.join("/"))
}

/// `verify_source_hashes`.
#[must_use]
pub fn verify_source_hashes(source_files: &Files, nodes: &[Node]) -> Vec<WarningRecord> {
    let by_key: BTreeMap<String, &String> = source_files
        .iter()
        .filter_map(|(path, content)| source_key(path).map(|key| (key, content)))
        .collect();
    let mut warnings = Vec::new();
    for node in nodes {
        let source = source_key(&node.source_path).and_then(|key| by_key.get(&key).copied());
        let Some(source) = source else {
            warnings.push(WarningRecord {
                code: "missing_source".to_owned(),
                message: format!("source note is missing for {}", node.id),
                bundle_path: Some(node.bundle_path.clone()),
                source_path: Some(node.source_path.clone()),
                expected_hash: Some(node.source_hash.clone()),
                actual_hash: None,
            });
            continue;
        };
        let actual_hash = sha256_bytes(source.as_bytes());
        if actual_hash != node.source_hash {
            warnings.push(WarningRecord {
                code: "stale_source_hash".to_owned(),
                message: format!("source hash differs for {}", node.id),
                bundle_path: Some(node.bundle_path.clone()),
                source_path: Some(node.source_path.clone()),
                expected_hash: Some(node.source_hash.clone()),
                actual_hash: Some(actual_hash),
            });
        }
    }
    warnings
}

/// `relation_from_context`.
#[must_use]
pub fn relation_from_context(context: &str, fallback: &str) -> String {
    let text = context.to_lowercase();
    let has = |needle: &str| text.contains(needle);
    let relation = if has("blocked by") || has("blocked_by") {
        "blocked_by"
    } else if has("unblocks") || has("unblock") {
        "unblocks"
    } else if has("previous slice") || has("depends on") || has("depends_on") {
        "depends_on"
    } else if has("source_prd") || has("source design") || has("source_design") || has("plan:") {
        "derived_from"
    } else if has("roadmap") {
        "documents"
    } else if has("acceptance") || has("verify") || has("test") {
        "verifies"
    } else if has("produced") || has("generated by") {
        "produced_by"
    } else {
        fallback
    };
    relation.to_owned()
}

/// `node_serves_default` over a node-like object (`type`, `record_status`,
/// `status`).
pub fn node_serves_default_value(node: &Map<String, Value>) -> Result<bool, OpsError> {
    let node_type = match node.get("type") {
        None => "None".to_owned(),
        Some(value) => py_str(value)?,
    };
    if node_type != "Decision" {
        return Ok(true);
    }
    let mut record_status = node.get("record_status").cloned().unwrap_or(Value::Null);
    if !truthy(&record_status) {
        record_status = node.get("status").cloned().unwrap_or(Value::Null);
    }
    let text = if truthy(&record_status) {
        py_str(&record_status)?
    } else {
        String::new()
    };
    Ok(py_strip(&text).to_lowercase() == "adopted")
}

/// `node_serves_default` for a [`Node`].
#[must_use]
pub fn node_serves_default(node: &Node) -> bool {
    if node.node_type != "Decision" {
        return true;
    }
    let status = node
        .record_status
        .as_deref()
        .filter(|text| !text.is_empty())
        .or(node.status.as_deref())
        .unwrap_or("");
    py_strip(status).to_lowercase() == "adopted"
}

/// `metadata_values`.
pub fn metadata_values(value: &Value) -> Result<Vec<String>, OpsError> {
    let mut values = Vec::new();
    match value {
        Value::Null => {}
        Value::Array(items) => {
            for item in items {
                let picked = match item {
                    Value::Object(map) => ["value", "target", "path"]
                        .iter()
                        .filter_map(|key| map.get(*key))
                        .find(|candidate| truthy(candidate))
                        .cloned()
                        .unwrap_or_else(|| json!("")),
                    other => other.clone(),
                };
                let text = py_str(&picked)?;
                let text = py_strip(&text);
                if !text.is_empty() {
                    values.push(text.to_owned());
                }
            }
        }
        scalar => {
            let text = py_str(scalar)?;
            let text = py_strip(&text);
            if !text.is_empty() {
                values.push(text.to_owned());
            }
        }
    }
    Ok(values)
}

/// Lookup maps as `graph_payload` builds them.
struct Lookup {
    by_bundle: BTreeMap<String, Node>,
    by_source: BTreeMap<String, Node>,
}

impl Lookup {
    fn new(nodes: &[Node]) -> Self {
        let mut by_bundle = BTreeMap::new();
        let mut by_source = BTreeMap::new();
        for node in nodes {
            by_bundle.insert(node.bundle_path.clone(), node.clone());
            by_source.insert(normalize_bundle_rel(&node.source_path), node.clone());
        }
        Self {
            by_bundle,
            by_source,
        }
    }
}

/// `resolve_metadata_target`.
fn resolve_metadata_target(raw_target: &str, lookup: &Lookup) -> Option<Node> {
    let mut target = py_strip(raw_target);
    if target.starts_with("[[") && target.ends_with("]]") && target.len() >= 4 {
        target = &target[2..target.len() - 2];
    }
    if let Some((before, _alias)) = target.split_once('|') {
        target = before;
    }
    let target = py_strip(target.split('#').next().unwrap_or(""));
    if target.is_empty() {
        return None;
    }
    let normalized = normalize_bundle_rel(target);
    if let Some(node) = lookup.by_bundle.get(&normalized) {
        return Some(node.clone());
    }
    if let Some(node) = lookup.by_source.get(&normalized) {
        return Some(node.clone());
    }
    let wanted = path_name(&normalized);
    let mut candidates = lookup
        .by_bundle
        .iter()
        .filter(|(rel, _)| path_name(rel) == wanted);
    match (candidates.next(), candidates.next()) {
        (Some((_, node)), None) => Some(node.clone()),
        _ => None,
    }
}

// --- Edges ------------------------------------------------------------------

/// `edge_id_for`.
#[must_use]
pub fn edge_id_for(
    from_id: &str,
    to_id: &str,
    relation_type: &str,
    source_path: &str,
    evidence_anchor: Option<&str>,
) -> String {
    let raw = [
        from_id,
        to_id,
        relation_type,
        source_path,
        evidence_anchor.unwrap_or(""),
    ]
    .join("\0");
    let digest = hex::encode(Sha256::digest(raw.as_bytes()));
    format!("edge--{}", &digest[..24])
}

/// `make_edge`.
#[must_use]
pub fn make_edge(
    from_id: &str,
    to_id: &str,
    relation_type: &str,
    source_path: &str,
    source_hash: &str,
    evidence_anchor: Option<&str>,
    generated_at: &str,
) -> Edge {
    let relation_type = if RELATION_TYPES.contains(&relation_type) {
        relation_type
    } else {
        "references"
    };
    Edge {
        edge_id: edge_id_for(from_id, to_id, relation_type, source_path, evidence_anchor),
        from_id: from_id.to_owned(),
        to_id: to_id.to_owned(),
        relation_type: relation_type.to_owned(),
        source_path: source_path.to_owned(),
        source_hash: source_hash.to_owned(),
        evidence_anchor: evidence_anchor.map(str::to_owned),
        generated_at: generated_at.to_owned(),
        confidence: json!(1.0),
        origin: "explicit".to_owned(),
        review_status: "accepted".to_owned(),
        extractor: IMPORTER_VERSION.to_owned(),
    }
}

fn node_edge(node: &Node, to_id: &str, relation: &str, anchor: &str, generated_at: &str) -> Edge {
    make_edge(
        &node.id,
        to_id,
        relation,
        &node.source_path,
        &node.source_hash,
        Some(anchor),
        generated_at,
    )
}

/// `extract_frontmatter_link_edges`.
fn extract_frontmatter_link_edges(
    bundle_files: &Files,
    node: &Node,
    generated_at: &str,
    lookup: &Lookup,
) -> Result<(Vec<Edge>, Vec<WarningRecord>), OpsError> {
    let text = read_text(bundle_files, &node.bundle_path)?;
    let (frontmatter_text, _body) = split_frontmatter(&text, &node.bundle_path)?;
    let frontmatter = parse_frontmatter_block(&frontmatter_text);
    let mut edges = Vec::new();
    let mut warnings = Vec::new();
    if !node_serves_default(node) {
        return Ok((edges, warnings));
    }
    if let Some(Value::Array(links)) = frontmatter.get("links") {
        for (index, link) in links.iter().enumerate() {
            let Value::Object(link) = link else {
                continue;
            };
            let field = |key: &str| -> Result<String, OpsError> {
                match link.get(key) {
                    Some(value) if truthy(value) => py_str(value),
                    _ => Ok(String::new()),
                }
            };
            let target = py_strip(&field("target")?).to_owned();
            if target.is_empty() {
                continue;
            }
            let Some(target_node) = resolve_metadata_target(&target, lookup) else {
                warnings.push(WarningRecord::new(
                    "missing_frontmatter_link_target",
                    format!("frontmatter.links[{index}] points to missing target: {target}"),
                    &node.bundle_path,
                    &node.source_path,
                ));
                continue;
            };
            let mut source_text = field("source")?;
            if source_text.is_empty() {
                source_text = field("label")?;
            }
            let relation = relation_from_context(&source_text, "references");
            edges.push(node_edge(
                node,
                &target_node.id,
                &relation,
                &format!("frontmatter.links[{index}]"),
                generated_at,
            ));
        }
    }
    let supersedes = metadata_values(frontmatter.get("supersedes").unwrap_or(&Value::Null))?;
    for (index, raw_target) in supersedes.iter().enumerate() {
        let Some(target_node) = resolve_metadata_target(raw_target, lookup) else {
            warnings.push(WarningRecord::new(
                "missing_supersedes_target",
                format!("supersedes[{index}] points to missing target: {raw_target}"),
                &node.bundle_path,
                &node.source_path,
            ));
            continue;
        };
        edges.push(node_edge(
            node,
            &target_node.id,
            "supersedes",
            &format!("frontmatter.supersedes[{index}]"),
            generated_at,
        ));
    }
    Ok((edges, warnings))
}

/// `extract_markdown_link_edges`.
fn extract_markdown_link_edges(
    bundle_files: &Files,
    node: &Node,
    generated_at: &str,
    lookup: &Lookup,
) -> Result<(Vec<Edge>, Vec<WarningRecord>), OpsError> {
    let text = read_text(bundle_files, &node.bundle_path)?;
    let (_frontmatter_text, body) = split_frontmatter(&text, &node.bundle_path)?;
    let mut edges = Vec::new();
    let mut warnings = Vec::new();
    if !node_serves_default(node) {
        return Ok((edges, warnings));
    }
    let mut current_heading = String::new();
    for (offset, line) in py_splitlines(&body).into_iter().enumerate() {
        let line_no = offset + 1;
        if let Some(heading) = heading_text(line) {
            current_heading = heading;
        }
        for href in markdown_link_hrefs(line) {
            let Some(target_rel) = resolve_bundle_link(&node.bundle_path, &href) else {
                continue;
            };
            let Some(target_node) = lookup.by_bundle.get(&normalize_bundle_rel(&target_rel)) else {
                warnings.push(WarningRecord::new(
                    "missing_markdown_link_target",
                    format!("body line {line_no} points to missing target: {href}"),
                    &node.bundle_path,
                    &node.source_path,
                ));
                continue;
            };
            let relation =
                relation_from_context(&format!("{current_heading} {line}"), "references");
            edges.push(node_edge(
                node,
                &target_node.id,
                &relation,
                &format!("line:{line_no}"),
                generated_at,
            ));
        }
    }
    Ok((edges, warnings))
}

/// `extract_index_edges`.
fn extract_index_edges(
    bundle_files: &Files,
    generated_at: &str,
    lookup: &Lookup,
) -> Result<(Node, Vec<Edge>, Vec<WarningRecord>), OpsError> {
    let raw = bundle_files
        .get("index.md")
        .ok_or_else(|| bad("bundle_files does not supply index.md"))?;
    let text = normalize_newlines(raw);
    let mut index_node = Node::new(
        "source--okf-bundle-index",
        "Source",
        "OKF PoC bundle index",
        "index.md",
        "index.md",
    );
    index_node.source_hash = sha256_bytes(raw.as_bytes());
    index_node.content_hash = Some(sha256_bytes(text.as_bytes()));
    index_node.status = Some("active".to_owned());
    let mut edges = Vec::new();
    let mut warnings = Vec::new();
    for (offset, line) in py_splitlines(&text).into_iter().enumerate() {
        let line_no = offset + 1;
        for href in index_link_hrefs(line) {
            let Some(target_rel) = resolve_bundle_link("index.md", &href) else {
                continue;
            };
            let Some(target_node) = lookup.by_bundle.get(&normalize_bundle_rel(&target_rel)) else {
                warnings.push(WarningRecord::new(
                    "missing_index_edge_target",
                    format!("index.md line {line_no} points to missing target: {href}"),
                    &target_rel,
                    "index.md",
                ));
                continue;
            };
            edges.push(make_edge(
                &index_node.id,
                &target_node.id,
                "documents",
                "index.md",
                &index_node.source_hash,
                Some(&format!("index.md:line:{line_no}")),
                generated_at,
            ));
        }
    }
    Ok((index_node, edges, warnings))
}

/// `dedupe_edges`: last edge per id, sorted by id.
#[must_use]
pub fn dedupe_edges(edges: Vec<Edge>) -> Vec<Edge> {
    let mut by_key: BTreeMap<String, Edge> = BTreeMap::new();
    for edge in edges {
        by_key.insert(edge.edge_id.clone(), edge);
    }
    by_key.into_values().collect()
}

/// `validate_edge_safety`.
pub fn validate_edge_safety(edges: &[Edge]) -> Result<(), OpsError> {
    for edge in edges {
        if edge.origin != "explicit" && edge.review_status == "accepted" {
            return fail(format!(
                "candidate edge cannot be accepted: {}",
                edge.edge_id
            ));
        }
        if edge.origin == "explicit" && edge.review_status != "accepted" {
            return fail(format!(
                "explicit edge must be accepted in this deterministic graph: {}",
                edge.edge_id
            ));
        }
        if edge.source_path.is_empty() || edge.source_hash.is_empty() {
            return fail(format!("edge is missing provenance: {}", edge.edge_id));
        }
    }
    Ok(())
}

// --- Hashes -----------------------------------------------------------------

/// `bundle_hash`: files ordered by path components.
#[must_use]
pub fn bundle_hash(bundle_files: &Files) -> String {
    let mut paths: Vec<&String> = bundle_files.keys().collect();
    paths.sort_by(|a, b| a.split('/').cmp(b.split('/')));
    let mut digest = Sha256::new();
    for path in paths {
        digest.update(path.as_bytes());
        digest.update([0u8]);
        digest.update(bundle_files[path].as_bytes());
        digest.update([0u8]);
    }
    format!("sha256:{}", hex::encode(digest.finalize()))
}

/// `normalize_generated_at_for_hash`.
#[must_use]
pub fn normalize_generated_at_for_hash(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, child)| {
                    let normalized = if key == "generated_at" {
                        json!("<normalized>")
                    } else {
                        normalize_generated_at_for_hash(child)
                    };
                    (key.clone(), normalized)
                })
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.iter().map(normalize_generated_at_for_hash).collect())
        }
        other => other.clone(),
    }
}

/// `json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))`.
fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical_json(&map[key], out);
            }
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

/// `normalized_payload_hash`.
#[must_use]
pub fn normalized_payload_hash(payload: &Value) -> String {
    let normalized = normalize_generated_at_for_hash(payload);
    let mut encoded = String::new();
    write_canonical_json(&normalized, &mut encoded);
    sha256_bytes(encoded.as_bytes())
}

// --- graph_payload ----------------------------------------------------------

/// Arguments of `graph_payload` besides the two file maps.
pub struct GraphOptions<'a> {
    pub generated_at: &'a str,
    pub bundle_path: &'a str,
    pub graph_schema: &'a str,
    pub namespace: Option<&'a str>,
    pub sensitivity: Option<&'a str>,
}

/// `graph_payload`.
pub fn graph_payload(
    bundle_files: &Files,
    source_files: &Files,
    options: &GraphOptions<'_>,
) -> Result<Value, OpsError> {
    let generated_at = options.generated_at;
    let (concept_paths, mut warnings) = extract_index_concept_paths(bundle_files)?;
    let mut concept_nodes = Vec::new();
    for rel in &concept_paths {
        concept_nodes.push(node_from_concept(bundle_files, rel)?);
    }
    let lookup = Lookup::new(&concept_nodes);
    let (index_node, index_edges, index_warnings) =
        extract_index_edges(bundle_files, generated_at, &lookup)?;
    warnings.extend(index_warnings);
    let mut all_nodes = vec![index_node];
    all_nodes.extend(concept_nodes.iter().cloned());
    warnings.extend(verify_source_hashes(source_files, &concept_nodes));

    let mut edges = index_edges;
    for node in &concept_nodes {
        let (frontmatter_edges, frontmatter_warnings) =
            extract_frontmatter_link_edges(bundle_files, node, generated_at, &lookup)?;
        let (markdown_edges, markdown_warnings) =
            extract_markdown_link_edges(bundle_files, node, generated_at, &lookup)?;
        edges.extend(frontmatter_edges);
        edges.extend(markdown_edges);
        warnings.extend(frontmatter_warnings);
        warnings.extend(markdown_warnings);
    }
    let edges = dedupe_edges(edges);
    validate_edge_safety(&edges)?;

    all_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    warnings.sort_by(|a, b| {
        let key = |warning: &WarningRecord| {
            (
                warning.code.clone(),
                warning.source_path.clone().unwrap_or_default(),
                warning.bundle_path.clone().unwrap_or_default(),
                warning.message.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    let mut nodes_payload: Vec<Value> = all_nodes.iter().map(Node::to_value).collect();
    let edges_payload: Vec<Value> = edges.iter().map(Edge::to_value).collect();
    let warnings_payload: Vec<Value> = warnings.iter().map(WarningRecord::to_value).collect();

    let mut payload = Map::new();
    payload.insert("schema_version".to_owned(), json!(GRAPH_SCHEMA_VERSION));
    payload.insert("importer".to_owned(), json!(IMPORTER_NAME));
    payload.insert("importer_version".to_owned(), json!(IMPORTER_VERSION));
    payload.insert("generated_at".to_owned(), json!(generated_at));
    payload.insert("bundle_path".to_owned(), json!(options.bundle_path));
    payload.insert("bundle_hash".to_owned(), json!(bundle_hash(bundle_files)));
    payload.insert("node_count".to_owned(), json!(nodes_payload.len()));
    payload.insert("edge_count".to_owned(), json!(edges_payload.len()));
    payload.insert("warning_count".to_owned(), json!(warnings_payload.len()));
    payload.insert(
        "candidate_relation_policy".to_owned(),
        candidate_relation_policy(),
    );
    let no_warnings = warnings_payload.is_empty();
    payload.insert("edges".to_owned(), Value::Array(edges_payload));
    payload.insert("warnings".to_owned(), Value::Array(warnings_payload));

    match options.graph_schema {
        "v2" => {
            let (Some(namespace), Some(sensitivity)) = (
                options.namespace.filter(|text| !text.is_empty()),
                options.sensitivity.filter(|text| !text.is_empty()),
            ) else {
                return fail("v2 graph output requires --namespace and --sensitivity");
            };
            payload.insert("schema_version".to_owned(), json!("okf-derived-graph.v2"));
            payload.insert("serving_valid".to_owned(), json!(no_warnings));
            for node in &mut nodes_payload {
                if let Value::Object(map) = node {
                    map.insert("namespace".to_owned(), json!(namespace));
                    map.insert("sensitivity".to_owned(), json!(sensitivity));
                }
            }
            payload.insert("nodes".to_owned(), Value::Array(nodes_payload));
            let hash = artifact::normalized_graph_hash(&payload).map_err(OpsError::from)?;
            payload.insert("normalized_graph_hash".to_owned(), json!(hash));
        }
        "v1" => {
            payload.insert("nodes".to_owned(), Value::Array(nodes_payload));
            let hash = normalized_payload_hash(&Value::Object(payload.clone()));
            payload.insert("normalized_graph_hash".to_owned(), json!(hash));
        }
        other => return fail(format!("unsupported graph schema selector: {other}")),
    }
    Ok(Value::Object(payload))
}

// --- stdio ------------------------------------------------------------------

fn field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a Value, OpsError> {
    request
        .get(name)
        .ok_or_else(|| bad(format!("{name} is required")))
}

fn str_field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a str, OpsError> {
    field(request, name)?
        .as_str()
        .ok_or_else(|| bad(format!("{name} must be a string")))
}

fn opt_str_field<'a>(
    request: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a str>, OpsError> {
    match request.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(bad(format!("{name} must be a string or null"))),
    }
}

fn files_field(request: &Map<String, Value>, name: &str) -> Result<Files, OpsError> {
    let Value::Object(map) = field(request, name)? else {
        return Err(bad(format!("{name} must be an object")));
    };
    map.iter()
        .map(|(path, content)| {
            content
                .as_str()
                .map(|text| (path.clone(), text.to_owned()))
                .ok_or_else(|| bad(format!("{name} values must be strings")))
        })
        .collect()
}

fn list_field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a Vec<Value>, OpsError> {
    field(request, name)?
        .as_array()
        .ok_or_else(|| bad(format!("{name} must be an array")))
}

fn nodes_field(request: &Map<String, Value>, name: &str) -> Result<Vec<Node>, OpsError> {
    list_field(request, name)?
        .iter()
        .map(Node::from_value)
        .collect()
}

fn edges_field(request: &Map<String, Value>, name: &str) -> Result<Vec<Edge>, OpsError> {
    list_field(request, name)?
        .iter()
        .map(Edge::from_value)
        .collect()
}

fn warnings_value(warnings: &[WarningRecord]) -> Value {
    Value::Array(warnings.iter().map(WarningRecord::to_value).collect())
}

fn edges_value(edges: &[Edge]) -> Value {
    Value::Array(edges.iter().map(Edge::to_value).collect())
}

/// Dispatch one stdio request.
///
/// # Errors
///
/// `invalid_request` for a malformed request, `failed` for the Python
/// `ImportError` message.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(bad("request must be a JSON object"));
    };
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("op must be a string"))?;
    match op {
        "graph_payload" => {
            let schema = opt_str_field(&request, "graph_schema")?.unwrap_or("v1");
            graph_payload(
                &files_field(&request, "bundle_files")?,
                &files_field(&request, "source_files")?,
                &GraphOptions {
                    generated_at: str_field(&request, "generated_at")?,
                    bundle_path: str_field(&request, "bundle_path")?,
                    graph_schema: schema,
                    namespace: opt_str_field(&request, "namespace")?,
                    sensitivity: opt_str_field(&request, "sensitivity")?,
                },
            )
        }
        "sha256_bytes" => Ok(json!(sha256_bytes(str_field(&request, "text")?.as_bytes()))),
        "yaml_unquote" => Ok(json!(yaml_unquote(str_field(&request, "value")?))),
        "split_frontmatter" => {
            let (frontmatter, body) = split_frontmatter(
                str_field(&request, "text")?,
                str_field(&request, "rel_path")?,
            )?;
            Ok(json!([frontmatter, body]))
        }
        "parse_frontmatter_block" => Ok(Value::Object(parse_frontmatter_block(str_field(
            &request,
            "frontmatter",
        )?))),
        "resolve_bundle_link" => Ok(resolve_bundle_link(
            str_field(&request, "from_rel")?,
            str_field(&request, "href")?,
        )
        .map_or(Value::Null, Value::String)),
        "normalize_bundle_rel" => Ok(json!(normalize_bundle_rel(str_field(&request, "rel")?))),
        "extract_index_concept_paths" => {
            let (paths, warnings) =
                extract_index_concept_paths(&files_field(&request, "bundle_files")?)?;
            Ok(json!([paths, warnings_value(&warnings)]))
        }
        "node_from_concept" => Ok(node_from_concept(
            &files_field(&request, "bundle_files")?,
            str_field(&request, "bundle_rel")?,
        )?
        .to_value()),
        "verify_source_hashes" => Ok(warnings_value(&verify_source_hashes(
            &files_field(&request, "source_files")?,
            &nodes_field(&request, "nodes")?,
        ))),
        "relation_from_context" => Ok(json!(relation_from_context(
            str_field(&request, "context")?,
            opt_str_field(&request, "fallback")?.unwrap_or("references"),
        ))),
        "node_serves_default" => {
            let Value::Object(node) = field(&request, "node")? else {
                return Err(bad("node must be an object"));
            };
            Ok(json!(node_serves_default_value(node)?))
        }
        "metadata_values" => Ok(json!(metadata_values(field(&request, "value")?)?)),
        "resolve_metadata_target" => {
            let lookup = Lookup::new(&nodes_field(&request, "nodes")?);
            Ok(
                resolve_metadata_target(str_field(&request, "raw_target")?, &lookup)
                    .map_or(Value::Null, |node| node.to_value()),
            )
        }
        "edge_id_for" => Ok(json!(edge_id_for(
            str_field(&request, "from_id")?,
            str_field(&request, "to_id")?,
            str_field(&request, "relation_type")?,
            str_field(&request, "source_path")?,
            opt_str_field(&request, "evidence_anchor")?,
        ))),
        "make_edge" => Ok(make_edge(
            str_field(&request, "from_id")?,
            str_field(&request, "to_id")?,
            str_field(&request, "relation_type")?,
            str_field(&request, "source_path")?,
            str_field(&request, "source_hash")?,
            opt_str_field(&request, "evidence_anchor")?,
            str_field(&request, "generated_at")?,
        )
        .to_value()),
        "extract_frontmatter_link_edges" | "extract_markdown_link_edges" => {
            let node = Node::from_value(field(&request, "node")?)?;
            let lookup = Lookup::new(&nodes_field(&request, "nodes")?);
            let bundle_files = files_field(&request, "bundle_files")?;
            let generated_at = str_field(&request, "generated_at")?;
            let (edges, warnings) = if op == "extract_frontmatter_link_edges" {
                extract_frontmatter_link_edges(&bundle_files, &node, generated_at, &lookup)?
            } else {
                extract_markdown_link_edges(&bundle_files, &node, generated_at, &lookup)?
            };
            Ok(json!([edges_value(&edges), warnings_value(&warnings)]))
        }
        "extract_index_edges" => {
            let lookup = Lookup::new(&nodes_field(&request, "nodes")?);
            let (node, edges, warnings) = extract_index_edges(
                &files_field(&request, "bundle_files")?,
                str_field(&request, "generated_at")?,
                &lookup,
            )?;
            Ok(json!([
                node.to_value(),
                edges_value(&edges),
                warnings_value(&warnings)
            ]))
        }
        "dedupe_edges" => Ok(edges_value(&dedupe_edges(edges_field(&request, "edges")?))),
        "validate_edge_safety" => {
            validate_edge_safety(&edges_field(&request, "edges")?)?;
            Ok(Value::Null)
        }
        "bundle_hash" => Ok(json!(bundle_hash(&files_field(&request, "bundle_files")?))),
        "normalize_generated_at_for_hash" => {
            Ok(normalize_generated_at_for_hash(field(&request, "value")?))
        }
        "normalized_payload_hash" => {
            let payload = field(&request, "payload")?;
            if !payload.is_object() {
                return Err(bad("payload must be an object"));
            }
            Ok(json!(normalized_payload_hash(payload)))
        }
        other => Err(bad(format!("unknown op: {other}"))),
    }
}
