//! Safety contract for local OKF derived artifacts (unstable).
//!
//! This crate ports the pure parts of `okf_artifact_contract.py`:
//! `sha256_bytes`, `normalize_path`, `canonical_graph_payload`,
//! `normalized_graph_hash` and the rules of `validate_graph`. Python remains
//! authoritative until a separate owner decision switches a controller.
//!
//! The crate is pure. It reads no file, checks no path on disk, creates no
//! directory or temp file, reads no clock and reaches no process, network or
//! Multica. `load_graph` and `atomic_write_json` are not ported: the vault
//! wrapper reads files and writes the returned bytes. Source files that
//! `validate_graph` would read from disk are supplied by the caller as a map of
//! normalized repo-relative path to content.
//!
//! Boundaries that differ from the Python module on purpose:
//!
//! - `secure_path` resolves symlinks and the real root on disk. Here the check
//!   is lexical: backslashes are separators, `.` and empty segments are
//!   dropped, `..` pops a segment, and a `..` above the root is `path_escape`.
//!   A drive-letter or UNC path is `absolute path escapes vault root`; a path
//!   with only a leading `/` or `\` is `path escapes vault root`, as pathlib
//!   reports it on Windows. The root is unknown, so an absolute path is never
//!   accepted as being inside it.
//! - Python reports a source that is not a regular file as `invalid_file`
//!   (`path is not a regular file: <path>`), because `validate_graph` calls
//!   `secure_path(..., regular_file=True)`. A source path absent from the
//!   supplied `source_files` therefore reports that same `invalid_file`
//!   code and message, which is what the Python-generated fixtures pin.
//! - Where Python would raise a non-contract exception (a node or edge that is
//!   not an object reaching the hash, an unhashable `schema_version` or edge
//!   endpoint) or format a value this crate does not reproduce (an array,
//!   object or an out-of-range float inside a message or sort key), the
//!   request is refused as `invalid_request`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const SCHEMA_V1: &str = "okf-derived-graph.v1";
const SCHEMA_V2: &str = "okf-derived-graph.v2";

const NODE_REQUIRED: [&str; 5] = ["id", "type", "title", "source_path", "source_hash"];
const EDGE_REQUIRED: [&str; 8] = [
    "edge_id",
    "from_id",
    "to_id",
    "relation_type",
    "source_path",
    "source_hash",
    "origin",
    "review_status",
];

/// `ArtifactContractError`: a stable code and the exact Python message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactContractError {
    /// Stable machine-readable code, for example `stale_graph`.
    pub code: String,
    /// Python's message text.
    pub message: String,
}

impl ArtifactContractError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ArtifactContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ArtifactContractError {}

/// Why a library call did not produce a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The contract refused the graph.
    Contract(ArtifactContractError),
    /// The input cannot be evaluated the way Python would (see the module docs).
    Request(String),
}

impl From<ArtifactContractError> for Error {
    fn from(value: ArtifactContractError) -> Self {
        Self::Contract(value)
    }
}

impl From<Error> for OpsError {
    fn from(value: Error) -> Self {
        match value {
            // The kit has one failure document, so both the code and the exact
            // Python text are pinned in its message.
            Error::Contract(err) => OpsError::failed(err.to_string()),
            Error::Request(message) => OpsError::invalid_request(message),
        }
    }
}

fn contract(code: &str, message: impl Into<String>) -> Error {
    Error::Contract(ArtifactContractError::new(code, message))
}

fn unsupported(what: &str) -> Error {
    Error::Request(format!("unsupported value: {what}"))
}

// --- Python value helpers ---------------------------------------------------

fn py_float(value: f64) -> Result<String, Error> {
    let magnitude = value.abs();
    if value.is_finite() && (magnitude == 0.0 || (1e-4..1e16).contains(&magnitude)) {
        Ok(format!("{value:?}"))
    } else {
        Err(unsupported("float outside the plain decimal range"))
    }
}

fn py_nonprintable(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{a0}'
                | '\u{ad}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200f}'
                | '\u{2028}'..='\u{202f}'
                | '\u{205f}'..='\u{206f}'
                | '\u{3000}'
                | '\u{feff}'
                | '\u{e000}'..='\u{f8ff}'
        )
}

/// `repr(str)`.
fn py_repr_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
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

fn py_number(number: &serde_json::Number) -> Result<String, Error> {
    if number.is_i64() || number.is_u64() {
        Ok(number.to_string())
    } else {
        py_float(number.as_f64().unwrap_or(f64::NAN))
    }
}

/// `repr(value)` for JSON scalars.
fn py_repr(value: Option<&Value>) -> Result<String, Error> {
    match value {
        None | Some(Value::Null) => Ok("None".to_owned()),
        Some(Value::Bool(true)) => Ok("True".to_owned()),
        Some(Value::Bool(false)) => Ok("False".to_owned()),
        Some(Value::Number(number)) => py_number(number),
        Some(Value::String(text)) => Ok(py_repr_string(text)),
        Some(Value::Array(_) | Value::Object(_)) => Err(unsupported("array or object")),
    }
}

/// `str(value)` for JSON scalars.
fn py_str(value: Option<&Value>) -> Result<String, Error> {
    match value {
        Some(Value::String(text)) => Ok(text.clone()),
        other => py_repr(other),
    }
}

/// Python truthiness of a JSON value (`None` is a missing key).
fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_none_or(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `value == count` for a JSON value and a Python `int`.
fn py_equals_count(value: Option<&Value>, count: usize) -> bool {
    match value {
        Some(Value::Bool(flag)) => usize::from(*flag) == count,
        Some(Value::Number(number)) => match number.as_u64() {
            Some(n) => usize::try_from(n).is_ok_and(|n| n == count),
            None => number.as_f64().is_some_and(|n| n == count as f64),
        },
        _ => false,
    }
}

fn py_is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

// --- Ported functions -------------------------------------------------------

/// `sha256_bytes`: `sha256:` plus lowercase hex of the bytes.
#[must_use]
pub fn sha256_bytes(value: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(value)))
}

/// `normalize_path`: `PurePosixPath(value.replace("\\", "/").lstrip("/")).as_posix()`.
#[must_use]
pub fn normalize_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    let segments: Vec<&str> = replaced
        .trim_start_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    if segments.is_empty() {
        ".".to_owned()
    } else {
        segments.join("/")
    }
}

fn sorted_entries(
    graph: &Map<String, Value>,
    key: &str,
    sort_key: &str,
) -> Result<Vec<Value>, Error> {
    let items = match graph.get(key) {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(Error::Request(format!("graph {key} must be an array"))),
    };
    let mut keyed = Vec::with_capacity(items.len());
    for item in items {
        let Value::Object(map) = item else {
            return Err(Error::Request(format!("graph {key} must hold objects")));
        };
        let text = match map.get(sort_key) {
            None => String::new(),
            other => py_str(other)?,
        };
        keyed.push((text, item.clone()));
    }
    // Stable, like Python's `sorted`: equal keys keep input order.
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, item)| item).collect())
}

/// `canonical_graph_payload`.
pub fn canonical_graph_payload(graph: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
    let mut payload: Map<String, Value> = graph
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "generated_at" | "normalized_graph_hash"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let nodes = sorted_entries(graph, "nodes", "id")?;
    let edges = sorted_entries(graph, "edges", "edge_id")?;
    payload.insert("nodes".to_owned(), Value::Array(nodes));
    payload.insert("edges".to_owned(), Value::Array(edges));
    Ok(payload)
}

/// `json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))`.
///
/// Floats use `serde_json`'s formatting, which matches Python's `repr` for
/// ordinary values but not for exponents (`1e21` against `1e+21`); integers
/// above `u64::MAX` are read as floats. Keep both out of hashed graphs.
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
            // `String` order is UTF-8 byte order, which is code point order.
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

/// `normalized_graph_hash`.
pub fn normalized_graph_hash(graph: &Map<String, Value>) -> Result<String, Error> {
    let payload = Value::Object(canonical_graph_payload(graph)?);
    let mut encoded = String::new();
    write_canonical_json(&payload, &mut encoded);
    Ok(sha256_bytes(encoded.as_bytes()))
}

/// Lexical stand-in for `secure_path(root, path, regular_file=True)` plus the
/// lookup of the file in the supplied sources. Returns the source bytes.
fn read_source<'a>(
    source_path: &str,
    source_files: &'a BTreeMap<String, Vec<u8>>,
) -> Result<&'a [u8], Error> {
    let chars: Vec<char> = source_path.chars().take(3).collect();
    let is_sep = |c: char| c == '/' || c == '\\';
    let has_drive = chars.len() >= 2 && chars[0].is_ascii_alphabetic() && chars[1] == ':';
    let absolute = (has_drive && chars.get(2).copied().is_some_and(is_sep))
        || (chars.len() >= 2 && is_sep(chars[0]) && is_sep(chars[1]));
    if absolute {
        return Err(contract(
            "path_escape",
            format!("absolute path escapes vault root: {source_path}"),
        ));
    }
    let escapes = || {
        contract(
            "path_escape",
            format!("path escapes vault root: {source_path}"),
        )
    };
    if has_drive || chars.first().copied().is_some_and(is_sep) {
        return Err(escapes());
    }
    let mut stack: Vec<&str> = Vec::new();
    for segment in source_path.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return Err(escapes());
                }
            }
            other => stack.push(other),
        }
    }
    let not_file = || {
        contract(
            "invalid_file",
            format!("path is not a regular file: {source_path}"),
        )
    };
    if stack.is_empty() {
        return Err(not_file());
    }
    source_files
        .get(&stack.join("/"))
        .map(Vec::as_slice)
        .ok_or_else(not_file)
}

fn in_ids(value: Option<&Value>, ids: &HashSet<String>) -> Result<bool, Error> {
    match value {
        Some(Value::String(text)) => Ok(ids.contains(text)),
        Some(Value::Array(_) | Value::Object(_)) => Err(unsupported("unhashable edge endpoint")),
        _ => Ok(false),
    }
}

/// `validate_graph`, without filesystem access. On success Python returns the
/// graph unchanged, so this returns nothing.
pub fn validate_graph(
    graph: &Map<String, Value>,
    require_v2: bool,
    source_files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    let schema = graph.get("schema_version");
    let schema_text = match schema {
        Some(Value::Array(_) | Value::Object(_)) => {
            return Err(unsupported("unhashable schema_version"))
        }
        Some(Value::String(text)) => Some(text.as_str()),
        _ => None,
    };
    let allowed =
        schema_text.is_some_and(|text| text == SCHEMA_V2 || (!require_v2 && text == SCHEMA_V1));
    if !allowed {
        return Err(contract(
            "unsupported_schema",
            format!("unsupported graph schema: {}", py_repr(schema)?),
        ));
    }
    let is_v2 = schema_text == Some(SCHEMA_V2);

    let (Some(Value::Array(nodes)), Some(Value::Array(edges)), Some(Value::Array(warnings))) = (
        graph.get("nodes"),
        graph.get("edges"),
        graph.get("warnings"),
    ) else {
        return Err(contract(
            "invalid_graph",
            "nodes, edges, and warnings must be arrays",
        ));
    };
    if !py_equals_count(graph.get("node_count"), nodes.len())
        || !py_equals_count(graph.get("edge_count"), edges.len())
        || !py_equals_count(graph.get("warning_count"), warnings.len())
    {
        return Err(contract(
            "invalid_graph",
            "graph counts differ from payload",
        ));
    }
    if !warnings.is_empty() {
        return Err(contract("stale_graph", "graph contains source warnings"));
    }
    let hash = normalized_graph_hash(graph)?;
    if graph.get("normalized_graph_hash") != Some(&Value::String(hash)) {
        return Err(contract(
            "graph_hash_mismatch",
            "normalized graph hash differs",
        ));
    }

    let mut ids: HashSet<String> = HashSet::new();
    let mut node_by_id: HashMap<String, &Map<String, Value>> = HashMap::new();
    for node in nodes {
        let required_missing = || contract("invalid_graph", "node required fields are missing");
        let Value::Object(node) = node else {
            return Err(required_missing());
        };
        let all_present = NODE_REQUIRED
            .iter()
            .all(|key| matches!(node.get(*key), Some(Value::String(text)) if !text.is_empty()));
        if !all_present {
            return Err(required_missing());
        }
        let id = node["id"].as_str().unwrap_or_default().to_owned();
        if ids.contains(&id) {
            return Err(contract(
                "invalid_graph",
                format!("duplicate node id: {id}"),
            ));
        }
        ids.insert(id.clone());
        node_by_id.insert(id.clone(), node);
        if is_v2 && (!py_truthy(node.get("namespace")) || !py_truthy(node.get("sensitivity"))) {
            return Err(contract(
                "invalid_graph",
                format!("v2 node lacks namespace/sensitivity: {id}"),
            ));
        }
        let source_path = node["source_path"].as_str().unwrap_or_default();
        if source_path != "index.md" {
            let content = read_source(source_path, source_files)?;
            if node["source_hash"].as_str() != Some(sha256_bytes(content).as_str()) {
                return Err(contract(
                    "stale_graph",
                    format!("source hash differs: {source_path}"),
                ));
            }
        }
    }

    for edge in edges {
        let required_missing = || contract("invalid_graph", "edge required fields are missing");
        let Value::Object(edge) = edge else {
            return Err(required_missing());
        };
        if !EDGE_REQUIRED.iter().all(|key| py_truthy(edge.get(*key))) {
            return Err(required_missing());
        }
        let edge_id = py_str(edge.get("edge_id"));
        if !in_ids(edge.get("from_id"), &ids)? || !in_ids(edge.get("to_id"), &ids)? {
            return Err(contract(
                "invalid_graph",
                format!("edge points to unknown node: {}", edge_id?),
            ));
        }
        let source_node = edge
            .get("from_id")
            .and_then(Value::as_str)
            .and_then(|id| node_by_id.get(id))
            .ok_or_else(|| unsupported("edge source node"))?;
        if source_node.get("type") == Some(&Value::String("Decision".to_owned())) {
            let status = ["record_status", "decision_status", "status"]
                .iter()
                .map(|key| source_node.get(*key))
                .find(|value| py_truthy(*value));
            if let Some(status) = status {
                let text = py_str(status)?;
                if text.trim_matches(py_is_space).to_lowercase() != "adopted" {
                    return Err(contract(
                        "unsafe_graph",
                        format!(
                            "candidate Decision Record cannot create served edge: {}",
                            edge_id?
                        ),
                    ));
                }
            }
        }
        let explicit = edge.get("origin") == Some(&json!("explicit"));
        let accepted = edge.get("review_status") == Some(&json!("accepted"));
        if !explicit || !accepted {
            return Err(contract(
                "unsafe_graph",
                format!("candidate edge cannot be served: {}", edge_id?),
            ));
        }
    }
    Ok(())
}

// --- Stdio request ----------------------------------------------------------

fn text_field<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    request
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

fn graph_field(request: &Map<String, Value>) -> Result<&Map<String, Value>, OpsError> {
    request
        .get("graph")
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("graph must be an object"))
}

fn source_files_field(request: &Map<String, Value>) -> Result<BTreeMap<String, Vec<u8>>, OpsError> {
    match request.get("source_files") {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(files)) => files
            .iter()
            .map(|(path, content)| {
                content
                    .as_str()
                    .map(|text| (path.clone(), text.as_bytes().to_vec()))
                    .ok_or_else(|| OpsError::invalid_request("source_files values must be strings"))
            })
            .collect(),
        Some(_) => Err(OpsError::invalid_request("source_files must be an object")),
    }
}

/// Handle one stdio request. Every request has an `op` string.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be an object"));
    };
    match text_field(&request, "op")? {
        "sha256_bytes" => {
            let text = text_field(&request, "text")?;
            Ok(json!({ "sha256": sha256_bytes(text.as_bytes()) }))
        }
        "normalize_path" => Ok(json!({ "path": normalize_path(text_field(&request, "path")?) })),
        "canonical_graph_payload" => {
            let payload = canonical_graph_payload(graph_field(&request)?)?;
            Ok(Value::Object(payload))
        }
        "normalized_graph_hash" => {
            Ok(json!({ "hash": normalized_graph_hash(graph_field(&request)?)? }))
        }
        "validate_graph" => {
            let graph = graph_field(&request)?;
            let require_v2 = match request.get("require_v2") {
                None => true,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err(OpsError::invalid_request("require_v2 must be a boolean")),
            };
            let source_files = source_files_field(&request)?;
            validate_graph(graph, require_v2, &source_files)?;
            Ok(Value::Object(graph.clone()))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_purepath() {
        for (input, expected) in [
            ("a\\b", "a/b"),
            ("///a//b/", "a/b"),
            ("./a/./b", "a/b"),
            ("a/../b/..", "a/../b/.."),
            ("", "."),
            ("/", "."),
            (".", "."),
        ] {
            assert_eq!(normalize_path(input), expected, "{input:?}");
        }
    }

    #[test]
    fn python_repr_of_strings() {
        assert_eq!(py_repr_string("a"), "'a'");
        assert_eq!(py_repr_string("it's"), "\"it's\"");
        assert_eq!(py_repr_string("a'\"b"), "'a\\'\"b'");
        assert_eq!(py_repr_string("a\nb\\"), "'a\\nb\\\\'");
        assert_eq!(py_repr_string("\u{1}\u{e9}"), "'\\x01é'");
    }

    #[test]
    fn python_truthiness_and_equality() {
        assert!(!py_truthy(Some(&json!(0.0))));
        assert!(!py_truthy(Some(&json!([]))));
        assert!(py_truthy(Some(&json!("x"))));
        assert!(py_equals_count(Some(&json!(2.0)), 2));
        assert!(py_equals_count(Some(&json!(true)), 1));
        assert!(!py_equals_count(None, 0));
    }

    #[test]
    fn canonical_json_sorts_keys_and_keeps_unicode() {
        let mut out = String::new();
        write_canonical_json(
            &json!({"b": [1, {"z": null, "a": "é\n"}], "a": true}),
            &mut out,
        );
        assert_eq!(out, "{\"a\":true,\"b\":[1,{\"a\":\"é\\n\",\"z\":null}]}");
    }
}
