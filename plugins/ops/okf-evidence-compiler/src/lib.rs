//! OKF evidence-packet compiler core (unstable).
//!
//! This crate ports the deterministic part of `okf_evidence_compiler.py`: the
//! constants, `load_contract`, `validate_request`, `qmd_path`, `path_allowed`,
//! `node_serves_default`, `graph_expand`, `manifest_scan`, `split_note`,
//! `extract_fields`, `decision_scope_allows` and `compile_packet`. Python
//! remains authoritative until a separate owner decision switches a caller.
//!
//! The crate is pure: no filesystem, clock, process, network or Multica
//! access. Discovery (`run_qmd` / `discover_qmd`), the SQLite cache and
//! `evaluate` stay in Python and are not exposed. The request carries
//! everything Python would have read: the contract text, the notes as
//! `{"path", "text"}` pairs, the graph JSON and the discovery outcome. The
//! non-deterministic packet fields (`generated_at`, `duration_ms`) arrive as
//! inputs.
//!
//! Boundaries that differ from Python on purpose:
//!
//! - Notes are supplied by path, so a path that is not among the notes behaves
//!   like a file Python cannot read: `compile_packet` skips it, and a graph
//!   node whose source is missing reports `invalid_file`. Path checks are
//!   lexical (see `okf-artifact-contract`).
//! - Python's `time.monotonic()` deadline is the optional input
//!   `deadline_after_sources`: the number of sources examined before the hard
//!   deadline passes. Trace stage `duration_ms` values are not measured and
//!   are always `0`.
//! - A Python exception that is not an `EvidenceCompilerError` (`qmd://` with
//!   fewer than four segments raises `IndexError`; a graph field Python would
//!   `str()` into an unsupported shape) is `invalid_request`.
//! - `\d` in `qmd_path` is ASCII digits only.
//! - Python's `status == "fallback"` assignment in `compile_packet` is dead
//!   code (it only runs when evidence is non-empty and then keeps the status),
//!   so `fallback` is never a packet status; `fallback_reason` carries the
//!   reason.
//!
//! An `EvidenceCompilerError` is returned as the Python CLI body
//! `{"ok": false, "error": {"code", "problem", "cause", "fix"}}` (`cause` is
//! the code, as the CLI prints it). A malformed request is the kit's
//! `invalid_request`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

use agentmesh_ops_kit::{ErrorKind, OpsError};
use agentmesh_ops_okf_artifact_contract::{normalize_path, validate_graph, Error as ArtifactError};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `SCRIPT_VERSION`.
pub const SCRIPT_VERSION: &str = "okf-evidence-compiler.v2";
/// `PACKET_SCHEMA`.
pub const PACKET_SCHEMA: &str = "evidence-packet.v1";
/// `MAX_QUERY_BYTES`.
pub const MAX_QUERY_BYTES: usize = 32 * 1024;
/// `MAX_SOURCE_BYTES`.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
/// `MAX_PACKET_BYTES`.
pub const MAX_PACKET_BYTES: usize = 64 * 1024;

const KINDS: [&str; 2] = ["Decision", "AgentRun"];
const SENSITIVITY: [&str; 4] = ["public", "internal", "private", "restricted"];

// --- Errors -----------------------------------------------------------------

/// `EvidenceCompilerError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceCompilerError {
    /// Stable code, for example `invalid_query`.
    pub code: String,
    /// Python's message.
    pub message: String,
    /// Python's `fix` text.
    pub fix: String,
}

impl EvidenceCompilerError {
    fn new(code: &str, message: impl Into<String>, fix: &str) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            fix: fix.to_owned(),
        }
    }

    /// The Python CLI error body.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "ok": false,
            "error": {
                "code": self.code,
                "problem": self.message,
                "cause": self.code,
                "fix": self.fix,
            }
        })
    }
}

enum Fail {
    Evidence(EvidenceCompilerError),
    Ops(OpsError),
}

impl From<OpsError> for Fail {
    fn from(value: OpsError) -> Self {
        Self::Ops(value)
    }
}

impl From<EvidenceCompilerError> for Fail {
    fn from(value: EvidenceCompilerError) -> Self {
        Self::Evidence(value)
    }
}

type R<T> = Result<T, Fail>;

fn bad(message: impl Into<String>) -> Fail {
    Fail::Ops(OpsError::invalid_request(message))
}

// --- Python text helpers ------------------------------------------------------

fn py_is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(py_is_space)
}

/// `.strip("'\"")`.
fn strip_quotes(text: &str) -> &str {
    text.trim_matches(|c| c == '\'' || c == '"')
}

/// `str.splitlines()`.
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
            let mut next = index + c.len_utf8();
            if c == '\r' {
                if let Some(&(_, '\n')) = chars.peek() {
                    chars.next();
                    next += 1;
                }
            }
            start = next;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `Path.read_text(encoding="utf-8-sig")`: drop a BOM, translate newlines.
fn read_text_view(raw: &str) -> String {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn take_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn sha256_bytes(value: &[u8]) -> String {
    let digest = Sha256::digest(value);
    let mut out = String::from("sha256:");
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// `re.sub(r"^\s*-\s+", "", line)`.
fn strip_dash(line: &str) -> &str {
    let rest = line.trim_start_matches(py_is_space);
    if let Some(after) = rest.strip_prefix('-') {
        let trimmed = after.trim_start_matches(py_is_space);
        if trimmed.len() < after.len() {
            return trimmed;
        }
    }
    line
}

/// Python truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `str(value)` for a string, integer, boolean or null.
fn py_str(value: &Value) -> R<String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Null => Ok("None".to_owned()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::Bool(false) => Ok("False".to_owned()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => Err(bad("value must be a string, integer, boolean or null")),
    }
}

fn py_str_opt(value: Option<&Value>) -> R<String> {
    value.map_or_else(|| Ok("None".to_owned()), py_str)
}

// --- A small backtracking matcher ------------------------------------------------
//
// The Python module parses its contract and notes with regular expressions
// whose backtracking behaviour decides edge cases (blank lines inside a block
// list, a heading whose text is on a later line). The crate cannot add the
// `regex` dependency, and `regex` has no backtracking anyway, so the handful of
// patterns are built from the pieces below, which keep Python's greedy, lazy
// and backtracking order.

enum Node {
    Lit(String),
    Bol,
    Eol,
    Class {
        pred: fn(char) -> bool,
        min: usize,
        max: usize,
        lazy: bool,
    },
    Cap(usize, Vec<Node>),
    Plus(Vec<Node>),
    OptNl,
}

type Caps = Vec<Option<(usize, usize)>>;

fn lit(text: &str) -> Node {
    Node::Lit(text.to_owned())
}

fn star(pred: fn(char) -> bool) -> Node {
    Node::Class {
        pred,
        min: 0,
        max: usize::MAX,
        lazy: false,
    }
}

fn plus(pred: fn(char) -> bool) -> Node {
    Node::Class {
        pred,
        min: 1,
        max: usize::MAX,
        lazy: false,
    }
}

fn is_ws(c: char) -> bool {
    py_is_space(c)
}

fn not_nl(c: char) -> bool {
    c != '\n'
}

fn not_bracket(c: char) -> bool {
    c != ']'
}

fn is_hash(c: char) -> bool {
    c == '#'
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

type Cont<'a> = &'a mut dyn FnMut(usize, &mut Caps) -> bool;

fn match_nodes(text: &[char], nodes: &[Node], pos: usize, caps: &mut Caps, k: Cont<'_>) -> bool {
    let Some((first, rest)) = nodes.split_first() else {
        return k(pos, caps);
    };
    match first {
        Node::Lit(literal) => {
            let mut at = pos;
            for expected in literal.chars() {
                if text.get(at) != Some(&expected) {
                    return false;
                }
                at += 1;
            }
            match_nodes(text, rest, at, caps, k)
        }
        Node::Bol => (pos == 0 || text[pos - 1] == '\n') && match_nodes(text, rest, pos, caps, k),
        Node::Eol => {
            (pos == text.len() || text[pos] == '\n') && match_nodes(text, rest, pos, caps, k)
        }
        Node::OptNl => {
            if text.get(pos) == Some(&'\n') && match_nodes(text, rest, pos + 1, caps, k) {
                return true;
            }
            match_nodes(text, rest, pos, caps, k)
        }
        Node::Class {
            pred,
            min,
            max,
            lazy,
        } => {
            let mut run = 0;
            while run < *max && text.get(pos + run).is_some_and(|c| pred(*c)) {
                run += 1;
            }
            if run < *min {
                return false;
            }
            if *lazy {
                for len in *min..=run {
                    if match_nodes(text, rest, pos + len, caps, k) {
                        return true;
                    }
                }
            } else {
                for len in (*min..=run).rev() {
                    if match_nodes(text, rest, pos + len, caps, k) {
                        return true;
                    }
                }
            }
            false
        }
        Node::Cap(index, inner) => {
            let index = *index;
            match_nodes(text, inner, pos, caps, &mut |end, caps: &mut Caps| {
                let previous = caps[index];
                caps[index] = Some((pos, end));
                if match_nodes(text, rest, end, caps, k) {
                    return true;
                }
                caps[index] = previous;
                false
            })
        }
        Node::Plus(inner) => repeat(text, inner, rest, pos, 0, caps, k),
    }
}

fn repeat(
    text: &[char],
    inner: &[Node],
    rest: &[Node],
    pos: usize,
    count: usize,
    caps: &mut Caps,
    k: Cont<'_>,
) -> bool {
    if match_nodes(text, inner, pos, caps, &mut |end, caps: &mut Caps| {
        end != pos && repeat(text, inner, rest, end, count + 1, caps, k)
    }) {
        return true;
    }
    count >= 1 && match_nodes(text, rest, pos, caps, k)
}

struct Found {
    start: usize,
    end: usize,
    caps: Caps,
}

/// `re.search` from `from`: the leftmost match.
fn search(text: &[char], nodes: &[Node], from: usize, groups: usize) -> Option<Found> {
    for start in from..=text.len() {
        let mut caps: Caps = vec![None; groups + 1];
        let mut end = None;
        if match_nodes(text, nodes, start, &mut caps, &mut |at, _| {
            end = Some(at);
            true
        }) {
            return end.map(|end| Found { start, end, caps });
        }
    }
    None
}

/// `re.match`: only at position 0.
fn match_start(text: &[char], nodes: &[Node], groups: usize) -> Option<Found> {
    let mut caps: Caps = vec![None; groups + 1];
    let mut end = None;
    if match_nodes(text, nodes, 0, &mut caps, &mut |at, _| {
        end = Some(at);
        true
    }) {
        return end.map(|end| Found {
            start: 0,
            end,
            caps,
        });
    }
    None
}

fn find_all(text: &[char], nodes: &[Node], groups: usize) -> Vec<Found> {
    let mut found = Vec::new();
    let mut from = 0;
    while from <= text.len() {
        let Some(hit) = search(text, nodes, from, groups) else {
            break;
        };
        from = if hit.end == hit.start {
            hit.end + 1
        } else {
            hit.end
        };
        found.push(hit);
    }
    found
}

fn group(text: &[char], found: &Found, index: usize) -> String {
    found.caps[index].map_or_else(String::new, |(start, end)| {
        text[start..end].iter().collect()
    })
}

// --- Contract and request ----------------------------------------------------------

/// `Contract`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    /// Namespace name to its roots.
    pub namespaces: BTreeMap<String, Vec<String>>,
    /// Namespace name to its default sensitivity.
    pub default_sensitivity: BTreeMap<String, String>,
    /// `restricted_path_fragments`.
    pub restricted_fragments: Vec<String>,
    /// `evaluation.source_contract`.
    pub evaluation_source: String,
    /// `fixture_ids`.
    pub fixture_ids: Vec<String>,
    /// `agent_run_fixture_ids` (a set in Python; sorted here).
    pub agent_run_ids: BTreeSet<String>,
}

impl Contract {
    fn to_json(&self) -> Value {
        json!({
            "namespaces": self.namespaces,
            "default_sensitivity": self.default_sensitivity,
            "restricted_fragments": self.restricted_fragments,
            "evaluation_source": self.evaluation_source,
            "fixture_ids": self.fixture_ids,
            "agent_run_ids": self.agent_run_ids,
        })
    }

    fn from_json(value: &Value) -> Result<Self, OpsError> {
        let object = value
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("contract must be an object"))?;
        let strings =
            |key: &str| -> Result<Vec<String>, OpsError> { string_list(object.get(key), key) };
        let mut namespaces = BTreeMap::new();
        for (name, roots) in object
            .get("namespaces")
            .and_then(Value::as_object)
            .ok_or_else(|| OpsError::invalid_request("contract.namespaces must be an object"))?
        {
            namespaces.insert(name.clone(), string_list(Some(roots), "namespace roots")?);
        }
        let mut default_sensitivity = BTreeMap::new();
        for (name, level) in object
            .get("default_sensitivity")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                OpsError::invalid_request("contract.default_sensitivity must be an object")
            })?
        {
            default_sensitivity.insert(
                name.clone(),
                level
                    .as_str()
                    .ok_or_else(|| OpsError::invalid_request("sensitivity must be a string"))?
                    .to_owned(),
            );
        }
        Ok(Self {
            namespaces,
            default_sensitivity,
            restricted_fragments: strings("restricted_fragments")?,
            evaluation_source: object
                .get("evaluation_source")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    OpsError::invalid_request("contract.evaluation_source must be a string")
                })?
                .to_owned(),
            fixture_ids: strings("fixture_ids")?,
            agent_run_ids: strings("agent_run_ids")?.into_iter().collect(),
        })
    }
}

fn string_list(value: Option<&Value>, name: &str) -> Result<Vec<String>, OpsError> {
    value
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be an array of strings")))?
        .iter()
        .map(|item| {
            item.as_str().map(str::to_owned).ok_or_else(|| {
                OpsError::invalid_request(format!("{name} must be an array of strings"))
            })
        })
        .collect()
}

/// `Request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `Decision` or `AgentRun`.
    pub kind: String,
    /// The query text.
    pub query: String,
    /// The contract namespace.
    pub namespace: String,
    /// Default `internal`.
    pub sensitivity_ceiling: String,
    /// Default 6.
    pub max_sources: i64,
    /// Default 30000.
    pub timeout_ms: i64,
    /// Default `hybrid`.
    pub mode: String,
    /// Default `current`.
    pub decision_scope: String,
}

fn request_from_json(value: Option<&Value>) -> Result<Request, OpsError> {
    let object = value
        .and_then(Value::as_object)
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let text = |key: &str, default: Option<&str>| -> Result<String, OpsError> {
        match (object.get(key), default) {
            (Some(Value::String(text)), _) => Ok(text.clone()),
            (None, Some(default)) => Ok(default.to_owned()),
            _ => Err(OpsError::invalid_request(format!(
                "request.{key} must be a string"
            ))),
        }
    };
    let number = |key: &str, default: i64| -> Result<i64, OpsError> {
        match object.get(key) {
            None => Ok(default),
            Some(value) => value.as_i64().ok_or_else(|| {
                OpsError::invalid_request(format!("request.{key} must be an integer"))
            }),
        }
    };
    Ok(Request {
        kind: text("kind", None)?,
        query: text("query", None)?,
        namespace: text("namespace", None)?,
        sensitivity_ceiling: text("sensitivity_ceiling", Some("internal"))?,
        max_sources: number("max_sources", 6)?,
        timeout_ms: number("timeout_ms", 30000)?,
        mode: text("mode", Some("hybrid"))?,
        decision_scope: text("decision_scope", Some("current"))?,
    })
}

// --- load_contract -----------------------------------------------------------------

/// `_yaml_list`.
fn yaml_list(block: &[char], key: &str) -> Vec<String> {
    let inline = [
        Node::Bol,
        star(is_ws),
        lit(&format!("{key}:")),
        star(is_ws),
        lit("["),
        Node::Cap(1, vec![star(not_bracket)]),
        lit("]"),
    ];
    if let Some(found) = search(block, &inline, 0, 1) {
        return group(block, &found, 1)
            .split(',')
            .filter(|item| !py_strip(item).is_empty())
            .map(|item| strip_quotes(py_strip(item)).to_owned())
            .collect();
    }
    let blocked = [
        Node::Bol,
        star(is_ws),
        lit(&format!("{key}:")),
        star(is_ws),
        lit("\n"),
        Node::Cap(
            1,
            vec![Node::Plus(vec![
                plus(is_ws),
                lit("-"),
                plus(is_ws),
                star(not_nl),
                Node::OptNl,
            ])],
        ),
    ];
    search(block, &blocked, 0, 1).map_or_else(Vec::new, |found| {
        let body = group(block, &found, 1);
        py_splitlines(&body)
            .into_iter()
            .map(|line| strip_quotes(py_strip(strip_dash(line))).to_owned())
            .collect()
    })
}

fn invalid_contract(message: &str, fix: &str) -> Fail {
    Fail::Evidence(EvidenceCompilerError::new("invalid_contract", message, fix))
}

/// `load_contract`, over the contract file's text.
fn load_contract(raw: &str) -> R<Contract> {
    let text = read_text_view(raw);
    let fence = text.find("```yaml").and_then(|start| {
        let after = &text[start + "```yaml".len()..];
        let body = after.trim_start_matches(py_is_space);
        body.find("```").map(|end| &body[..end])
    });
    let Some(block) =
        fence.filter(|block| block.contains("schema_version: okf-evidence-contract.v2"))
    else {
        return Err(invalid_contract(
            "v2 YAML contract was not found",
            "Use the reviewed v2 contract file.",
        ));
    };
    let chars: Vec<char> = block.chars().collect();

    let namespace_pattern = [
        lit("- namespace:"),
        star(is_ws),
        Node::Cap(1, vec![plus(not_nl)]),
        lit("\n"),
        plus(is_ws),
        lit("roots:"),
        star(is_ws),
        lit("\n"),
        Node::Cap(
            2,
            vec![Node::Plus(vec![
                plus(is_ws),
                lit("-"),
                plus(is_ws),
                star(not_nl),
                lit("\n"),
            ])],
        ),
        plus(is_ws),
        lit("default_sensitivity:"),
        star(is_ws),
        Node::Cap(3, vec![plus(not_nl)]),
    ];
    let mut namespaces = BTreeMap::new();
    let mut default_sensitivity = BTreeMap::new();
    for found in find_all(&chars, &namespace_pattern, 3) {
        let name = py_strip(&group(&chars, &found, 1)).to_owned();
        let roots_text = group(&chars, &found, 2);
        let roots = py_splitlines(&roots_text)
            .into_iter()
            .map(|line| py_strip(strip_dash(line)).to_owned())
            .collect();
        namespaces.insert(name.clone(), roots);
        default_sensitivity.insert(name, py_strip(&group(&chars, &found, 3)).to_owned());
    }
    let source = search(
        &chars,
        &[
            lit("source_contract:"),
            star(is_ws),
            Node::Cap(1, vec![plus(not_nl)]),
        ],
        0,
        1,
    );
    let fixtures = yaml_list(&chars, "fixture_ids");
    let agent_runs: BTreeSet<String> = yaml_list(&chars, "agent_run_fixture_ids")
        .into_iter()
        .collect();
    let expected: Vec<String> = (1..=20).map(|index| format!("Q{index:02}")).collect();
    if fixtures != expected {
        return Err(invalid_contract(
            "evaluation fixture IDs must be exactly Q01..Q20",
            "Fix the reviewed contract.",
        ));
    }
    let Some(source) = source.filter(|_| !namespaces.is_empty()) else {
        return Err(invalid_contract(
            "namespace or evaluation source is missing",
            "Fix the reviewed contract.",
        ));
    };
    Ok(Contract {
        namespaces,
        default_sensitivity,
        restricted_fragments: yaml_list(&chars, "restricted_path_fragments"),
        evaluation_source: py_strip(&group(&chars, &source, 1)).to_owned(),
        fixture_ids: fixtures,
        agent_run_ids: agent_runs,
    })
}

// --- validate_request ------------------------------------------------------------------

fn evidence_error(code: &str, message: String, fix: &str) -> Fail {
    Fail::Evidence(EvidenceCompilerError::new(code, message, fix))
}

/// `validate_request`.
fn validate_request(request: &Request, contract: &Contract) -> R<()> {
    if !KINDS.contains(&request.kind.as_str()) {
        return Err(evidence_error(
            "invalid_kind",
            format!("unsupported packet kind: {}", request.kind),
            "Use Decision or AgentRun.",
        ));
    }
    if py_strip(&request.query).is_empty() || request.query.len() > MAX_QUERY_BYTES {
        return Err(evidence_error(
            "invalid_query",
            "query must be non-empty and at most 32 KiB".to_owned(),
            "Provide a shorter query via --query-file.",
        ));
    }
    if !contract.namespaces.contains_key(&request.namespace) {
        return Err(evidence_error(
            "invalid_namespace",
            format!("unknown namespace: {}", request.namespace),
            "Choose a namespace from the reviewed contract.",
        ));
    }
    if !SENSITIVITY.contains(&request.sensitivity_ceiling.as_str())
        || request.sensitivity_ceiling == "restricted"
    {
        return Err(evidence_error(
            "invalid_sensitivity",
            "sensitivity ceiling must be public, internal, or private".to_owned(),
            "Use an allowed local ceiling.",
        ));
    }
    if !(1..=12).contains(&request.max_sources) || !(1000..=30000).contains(&request.timeout_ms) {
        return Err(evidence_error(
            "invalid_limit",
            "max_sources or timeout is outside the pilot bounds".to_owned(),
            "Use 1..12 sources and 1000..30000 ms.",
        ));
    }
    if !["hybrid", "qmd_only", "graph_only"].contains(&request.mode.as_str()) {
        return Err(evidence_error(
            "invalid_mode",
            format!("unknown mode: {}", request.mode),
            "Use hybrid, qmd_only, or graph_only.",
        ));
    }
    if !["current", "historical", "review"].contains(&request.decision_scope.as_str()) {
        return Err(evidence_error(
            "invalid_decision_scope",
            format!("unknown decision scope: {}", request.decision_scope),
            "Use current, historical, or review.",
        ));
    }
    Ok(())
}

// --- qmd_path -----------------------------------------------------------------------------

/// `urllib.parse.unquote`.
fn unquote(value: &str) -> String {
    if !value.contains('%') {
        return value.to_owned();
    }
    let bytes = value.as_bytes();
    let mut out = String::new();
    let mut run: Vec<u8> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                run.push(u8::try_from(high * 16 + low).unwrap_or(0));
                index += 3;
                continue;
            }
        }
        if !run.is_empty() {
            out.push_str(&String::from_utf8_lossy(&run));
            run.clear();
        }
        let c = value[index..].chars().next().unwrap_or('\u{fffd}');
        out.push(c);
        index += c.len_utf8();
    }
    if !run.is_empty() {
        out.push_str(&String::from_utf8_lossy(&run));
    }
    out
}

/// `qmd_path`.
fn qmd_path(value: &str) -> R<String> {
    let mut raw = unquote(value);
    if raw.starts_with("qmd://") {
        let parts: Vec<&str> = raw.splitn(4, '/').collect();
        if parts.len() < 4 {
            return Err(bad("qmd:// path has fewer than four segments"));
        }
        raw = parts[3].to_owned();
    }
    let mut raw = raw.replace('\\', "/").trim_start_matches('/').to_owned();
    for (alias, canonical) in [
        ("1-Fleeting/", "1_Fleeting/"),
        ("2-Literature/", "2_Literature/"),
        ("3-Permanent/", "3_Permanent/"),
        ("4-Project/", "4_Project/"),
        ("5-Structure/", "5_Structure/"),
    ] {
        if let Some(rest) = raw.strip_prefix(alias) {
            raw = format!("{canonical}{rest}");
        }
    }
    // re.sub(r":\d+$", "", raw): `$` also matches before one trailing newline.
    let (body, tail) = raw
        .strip_suffix('\n')
        .map_or((raw.as_str(), ""), |body| (body, "\n"));
    let digits_trimmed = body.trim_end_matches(|c: char| c.is_ascii_digit());
    if digits_trimmed.len() < body.len() {
        if let Some(without_colon) = digits_trimmed.strip_suffix(':') {
            return Ok(format!("{without_colon}{tail}"));
        }
    }
    Ok(raw)
}

// --- path_allowed ---------------------------------------------------------------------------

fn namespace_roots<'a>(contract: &'a Contract, request: &Request) -> R<&'a Vec<String>> {
    contract
        .namespaces
        .get(&request.namespace)
        .ok_or_else(|| bad("request.namespace is not in the contract"))
}

/// `path_allowed`.
fn path_allowed(path: &str, request: &Request, contract: &Contract) -> R<(bool, &'static str)> {
    let normalized = normalize_path(path).to_lowercase();
    if normalized.contains("/data/okf-") || normalized.contains("/data/okf_") {
        return Ok((false, "derived_artifact"));
    }
    if contract
        .restricted_fragments
        .iter()
        .any(|fragment| normalized.contains(&fragment.to_lowercase()))
    {
        return Ok((false, "restricted_path"));
    }
    let roots = namespace_roots(contract, request)?;
    let inside = roots
        .iter()
        .any(|root| path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/'))));
    if !inside {
        return Ok((false, "outside_namespace"));
    }
    Ok((true, "accepted"))
}

// --- node_serves_default / graph_expand --------------------------------------------------

/// `node_serves_default`.
fn node_serves_default(node: &Map<String, Value>) -> R<bool> {
    let kind = match node.get("type") {
        Some(value) if truthy(Some(value)) => py_str(value)?,
        _ => String::new(),
    };
    if kind != "Decision" {
        return Ok(true);
    }
    let status = ["record_status", "decision_status", "status"]
        .iter()
        .map(|key| node.get(*key))
        .find(|value| truthy(*value))
        .unwrap_or_else(|| node.get("status"));
    let status = match status {
        None | Some(Value::Null) => return Ok(true),
        Some(value) => py_str(value)?,
    };
    if py_strip(&status).is_empty() {
        return Ok(true);
    }
    Ok(py_strip(&status).to_lowercase() == "adopted")
}

struct Expansion {
    paths: Vec<String>,
    edges: Vec<Value>,
    limited: bool,
}

fn object_items<'a>(graph: &'a Map<String, Value>, key: &str) -> R<Vec<&'a Map<String, Value>>> {
    match graph.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_object()
                    .ok_or_else(|| bad(format!("graph {key} must hold objects")))
            })
            .collect(),
        Some(_) => Err(bad(format!("graph {key} must be an array"))),
    }
}

fn sort_text(map: &Map<String, Value>, key: &str) -> R<String> {
    map.get(key).map_or_else(|| Ok(String::new()), py_str)
}

/// `graph_expand`.
fn graph_expand(
    graph: &Map<String, Value>,
    seeds: &[String],
    max_hops: usize,
    max_nodes: usize,
    fanout: usize,
) -> R<Expansion> {
    let node_list = object_items(graph, "nodes")?;
    let mut nodes: HashMap<String, &Map<String, Value>> = HashMap::new();
    for node in &node_list {
        let id = py_str(node.get("id").ok_or_else(|| bad("graph node lacks id"))?)?;
        nodes.insert(id, node);
    }
    let mut by_path: HashMap<String, String> = HashMap::new();
    for node in &node_list {
        let id = py_str(node.get("id").unwrap_or(&Value::Null))?;
        let source = node
            .get("source_path")
            .map_or_else(|| Ok(String::new()), py_str)?;
        by_path.insert(qmd_path(&source)?, id);
    }
    let edge_list = object_items(graph, "edges")?;
    let mut adjacency: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    for (index, edge) in edge_list.iter().enumerate() {
        if edge.get("origin") != Some(&json!("explicit"))
            || edge.get("review_status") != Some(&json!("accepted"))
        {
            continue;
        }
        let from_id = py_str_opt(edge.get("from_id"))?;
        let to_id = py_str_opt(edge.get("to_id"))?;
        let (Some(from_node), Some(to_node)) = (nodes.get(&from_id), nodes.get(&to_id)) else {
            continue;
        };
        if !node_serves_default(from_node)? || !node_serves_default(to_node)? {
            continue;
        }
        adjacency
            .entry(from_id.clone())
            .or_default()
            .push((to_id.clone(), index));
        adjacency.entry(to_id).or_default().push((from_id, index));
    }
    let mut queue: VecDeque<(usize, String)> = VecDeque::new();
    for seed in seeds {
        if let Some(id) = by_path.get(&qmd_path(seed)?) {
            queue.push_back((0, id.clone()));
        }
    }
    let mut visited: HashSet<String> = HashSet::new();
    let mut ordered: Vec<String> = Vec::new();
    let mut used: Vec<usize> = Vec::new();
    let mut limited = false;
    while !queue.is_empty() && visited.len() < max_nodes {
        let Some((depth, id)) = queue.pop_front() else {
            break;
        };
        if visited.contains(&id) {
            continue;
        }
        visited.insert(id.clone());
        let node = nodes[&id];
        if !node_serves_default(node)? {
            continue;
        }
        let source = node
            .get("source_path")
            .map_or_else(|| Ok(String::new()), py_str)?;
        let path = qmd_path(&source)?;
        if !path.is_empty() && path != "index.md" {
            ordered.push(path);
        }
        if depth >= max_hops {
            continue;
        }
        let mut links: Vec<(String, String, String, usize)> = Vec::new();
        for (neighbor, index) in adjacency.get(&id).map_or(&[][..], Vec::as_slice) {
            let edge = edge_list[*index];
            links.push((
                sort_text(edge, "relation_type")?,
                sort_text(edge, "edge_id")?,
                neighbor.clone(),
                *index,
            ));
        }
        links.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
        if links.len() > fanout {
            limited = true;
        }
        for (_, _, neighbor, index) in links.into_iter().take(fanout) {
            if !visited.contains(&neighbor) {
                used.push(index);
                queue.push_back((depth + 1, neighbor));
            }
        }
    }
    if !queue.is_empty() {
        limited = true;
    }
    let mut seen: HashSet<String> = HashSet::new();
    let paths = ordered
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect();
    // `{str(edge["edge_id"]): edge ...}`: first key position, last value.
    let mut slots: Vec<usize> = Vec::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    for index in used {
        let edge_id = py_str(
            edge_list[index]
                .get("edge_id")
                .ok_or_else(|| bad("graph edge lacks edge_id"))?,
        )?;
        if let Some(slot) = position.get(&edge_id) {
            slots[*slot] = index;
        } else {
            position.insert(edge_id, slots.len());
            slots.push(index);
        }
    }
    Ok(Expansion {
        paths,
        edges: slots
            .into_iter()
            .map(|index| Value::Object(edge_list[index].clone()))
            .collect(),
        limited,
    })
}

// --- Notes and manifest_scan --------------------------------------------------------------

/// Notes keyed by their normalized path.
struct Notes(BTreeMap<String, String>);

impl Notes {
    fn from_json(value: Option<&Value>) -> Result<Self, OpsError> {
        let mut map = BTreeMap::new();
        for note in value
            .and_then(Value::as_array)
            .ok_or_else(|| OpsError::invalid_request("notes must be an array"))?
        {
            let object = note
                .as_object()
                .ok_or_else(|| OpsError::invalid_request("notes must hold objects"))?;
            let (Some(path), Some(text)) = (
                object.get("path").and_then(Value::as_str),
                object.get("text").and_then(Value::as_str),
            ) else {
                return Err(OpsError::invalid_request("notes need string path and text"));
            };
            map.insert(normalize_path(path), text.to_owned());
        }
        Ok(Self(map))
    }

    fn get(&self, path: &str) -> Option<&String> {
        self.0.get(&normalize_path(path))
    }

    fn source_files(&self) -> BTreeMap<String, Vec<u8>> {
        self.0
            .iter()
            .map(|(path, text)| (path.clone(), text.as_bytes().to_vec()))
            .collect()
    }
}

/// `Path.stem`.
fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot < name.len() - 1 => name[..dot].to_owned(),
        _ => name.to_owned(),
    }
}

fn query_terms(query: &str) -> Vec<String> {
    let is_term = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-');
    let mut terms = Vec::new();
    let mut current = String::new();
    for c in query.chars().chain(std::iter::once('\u{0}')) {
        if is_term(c) {
            current.push(c);
        } else {
            if current.chars().count() >= 3 {
                terms.push(current.to_lowercase());
            }
            current.clear();
        }
    }
    terms
}

/// `manifest_scan`.
fn manifest_scan(
    notes: &Notes,
    request: &Request,
    contract: &Contract,
    limit: usize,
) -> R<Vec<String>> {
    let terms = query_terms(&request.query);
    let mut scored: Vec<(i64, String)> = Vec::new();
    for root in namespace_roots(contract, request)? {
        let base = normalize_path(root);
        for (rel, raw) in &notes.0 {
            let under_root = base == "."
                || rel == &base
                || (rel.starts_with(&format!("{base}/")) && rel.ends_with(".md"));
            if !under_root || raw.len() > MAX_SOURCE_BYTES {
                continue;
            }
            if !path_allowed(rel, request, contract)?.0 {
                continue;
            }
            let view = read_text_view(raw);
            let haystack =
                format!("{} {}", file_stem(rel), take_chars(&view, 32768)).to_lowercase();
            let score = terms.iter().filter(|term| haystack.contains(*term)).count();
            if score > 0 {
                scored.push((-i64::try_from(score).unwrap_or(i64::MAX), rel.clone()));
            }
        }
    }
    scored.sort();
    Ok(scored
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect())
}

// --- split_note / extract_fields -------------------------------------------------------------

struct Split {
    front: BTreeMap<String, String>,
    headings: Vec<(String, String)>,
}

/// `split_note`.
fn split_note(text: &str) -> Split {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut front = BTreeMap::new();
    let mut body: &str = &text;
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some((raw, after)) = rest.split_once("\n---\n") {
            body = after;
            let line_pattern = [
                Node::Cap(1, vec![plus(is_key_char)]),
                lit(":"),
                star(is_ws),
                Node::Cap(2, vec![star(not_nl)]),
            ];
            for line in py_splitlines(raw) {
                let chars: Vec<char> = line.chars().collect();
                if let Some(found) = match_start(&chars, &line_pattern, 2) {
                    let value = group(&chars, &found, 2);
                    if !py_strip(&value).is_empty() {
                        front.insert(
                            group(&chars, &found, 1).to_lowercase(),
                            strip_quotes(py_strip(&value)).to_owned(),
                        );
                    }
                }
            }
        }
    }
    let chars: Vec<char> = body.chars().collect();
    let heading_pattern = [
        Node::Bol,
        Node::Cap(
            1,
            vec![Node::Class {
                pred: is_hash,
                min: 1,
                max: 6,
                lazy: false,
            }],
        ),
        plus(is_ws),
        Node::Cap(
            2,
            vec![Node::Class {
                pred: not_nl,
                min: 1,
                max: usize::MAX,
                lazy: true,
            }],
        ),
        star(is_ws),
        Node::Eol,
    ];
    let matches = find_all(&chars, &heading_pattern, 2);
    let mut headings = Vec::new();
    for (index, found) in matches.iter().enumerate() {
        let level = found.caps[1].map_or(0, |(start, end)| end - start);
        let mut end = chars.len();
        for later in &matches[index + 1..] {
            let later_level = later.caps[1].map_or(0, |(start, end)| end - start);
            if later_level <= level {
                end = later.start;
                break;
            }
        }
        let title = group(&chars, found, 2);
        let content: String = chars[found.end..end].iter().collect();
        headings.push((py_strip(&title).to_owned(), py_strip(&content).to_owned()));
    }
    Split { front, headings }
}

/// Insertion-ordered string fields (a Python `dict[str, str]`).
#[derive(Default)]
struct Fields(Vec<(String, String)>);

impl Fields {
    fn get(&self, key: &str) -> Option<&String> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, v)| v)
    }

    fn set(&mut self, key: &str, value: String) {
        if let Some(slot) = self.0.iter_mut().find(|(name, _)| name == key) {
            slot.1 = value;
        } else {
            self.0.push((key.to_owned(), value));
        }
    }

    fn set_default(&mut self, key: &str, value: String) {
        if self.get(key).is_none() {
            self.0.push((key.to_owned(), value));
        }
    }

    fn to_json(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                .collect(),
        )
    }
}

fn joined(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// `extract_fields`.
fn extract_fields(kind: &str, text: &str) -> R<Fields> {
    let split = split_note(text);
    let mut fields = Fields::default();
    let aliases: Vec<(&str, &[&str])>;
    if kind == "Decision" {
        let mut metadata: Map<String, Value> = split
            .front
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect();
        let has = |key: &str| split.front.get(key).is_some_and(|value| !value.is_empty());
        if !has("decision_status") && !has("status") {
            for (heading, content) in &split.headings {
                if py_strip(heading).to_lowercase() == "status" && !content.is_empty() {
                    metadata.insert("status".to_owned(), Value::String(content.clone()));
                    break;
                }
            }
        }
        let normalized = match agentmesh_ops_okf_decision_contract::handle(json!({
            "op": "normalize_decision_metadata",
            "frontmatter": Value::Object(metadata),
        })) {
            Ok(value) => value,
            Err(error) if error.kind == ErrorKind::Failed => {
                return Err(evidence_error(
                    "invalid_decision_record",
                    error.message,
                    "Fix Decision Record lifecycle metadata.",
                ));
            }
            Err(error) => return Err(Fail::Ops(error)),
        };
        let text_of = |key: &str| -> String {
            normalized
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        fields.set("record_status", text_of("decision_status"));
        fields.set("decision_status", text_of("decision_status"));
        fields.set("review_status", text_of("review_status"));
        fields.set("recorded_by", text_of("recorded_by"));
        fields.set("adoption_mode", text_of("adoption_mode"));
        fields.set("impact", text_of("impact"));
        if let Some(kind) = normalized
            .get("decision_kind")
            .and_then(Value::as_str)
            .filter(|kind| !kind.is_empty())
        {
            fields.set("decision_kind", kind.to_owned());
        }
        for key in ["source_refs", "supersedes"] {
            let value = joined(normalized.get(key));
            if normalized
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
            {
                fields.set(key, value);
            }
        }
        aliases = vec![
            ("decision", &["decision", "決定"][..]),
            (
                "rationale",
                &["rationale", "why", "理由", "背景", "context"][..],
            ),
            (
                "alternatives",
                &["alternatives", "alternatives considered", "代替案"][..],
            ),
            ("consequences", &["consequences", "影響"][..]),
        ];
        for key in ["decision", "rationale", "alternatives", "consequences"] {
            if let Some(value) = split.front.get(key).filter(|value| !value.is_empty()) {
                fields.set(key, value.clone());
            }
        }
    } else {
        aliases = vec![
            ("source_issue", &["issue", "source issue"][..]),
            ("run_id", &["run", "run id", "attempt"][..]),
            (
                "artifact",
                &["evidence", "artifacts", "artifact", "handoff"][..],
            ),
            ("outcome", &["outcome", "result", "status"][..]),
        ];
        for key in [
            "source_issue",
            "issue_key",
            "run_id",
            "attempt",
            "artifact",
            "evidence",
            "status",
        ] {
            if let Some(value) = split.front.get(key).filter(|value| !value.is_empty()) {
                let target = match key {
                    "source_issue" | "issue_key" => "source_issue",
                    "run_id" | "attempt" => "run_id",
                    "artifact" | "evidence" => "artifact",
                    _ => "outcome",
                };
                fields.set_default(target, value.clone());
            }
        }
    }
    let lowered: Vec<(String, &String)> = split
        .headings
        .iter()
        .map(|(title, content)| (title.to_lowercase(), content))
        .collect();
    for (field, names) in aliases {
        if fields.get(field).is_some() {
            continue;
        }
        for (title, content) in &lowered {
            if names.contains(&title.as_str()) && !content.is_empty() {
                fields.set(field, take_chars(content, 8192));
                break;
            }
        }
    }
    Ok(fields)
}

/// `decision_scope_allows`.
fn decision_scope_allows(fields: &Fields, scope: &str) -> bool {
    let status = fields
        .get("record_status")
        .map_or("adopted", String::as_str);
    match scope {
        "current" => status == "adopted",
        "review" => status == "candidate" || status == "deferred",
        _ => ["candidate", "adopted", "rejected", "deferred", "superseded"].contains(&status),
    }
}

// --- compile_packet ------------------------------------------------------------------------------

/// `_evidence`. `None` when Python skips the path (unreadable, oversized or an
/// invalid Decision Record).
fn build_evidence(
    path: &str,
    notes: &Notes,
    kind: &str,
    sensitivity: &str,
) -> R<Option<(Map<String, Value>, Fields)>> {
    let Some(raw) = notes.get(path) else {
        return Ok(None);
    };
    if raw.len() > MAX_SOURCE_BYTES {
        return Ok(None);
    }
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let fields = match extract_fields(kind, text) {
        Ok(fields) => fields,
        Err(Fail::Evidence(_)) => return Ok(None),
        Err(other) => return Err(other),
    };
    let title = py_splitlines(text)
        .into_iter()
        .find_map(|line| {
            line.strip_prefix("# ")
                .map(|rest| py_strip(rest).to_owned())
        })
        .unwrap_or_else(|| file_stem(&normalize_path(path)));
    let excerpt = ["decision", "rationale", "alternatives", "outcome"]
        .iter()
        .find_map(|key| fields.get(key).filter(|value| !value.is_empty()).cloned())
        .unwrap_or(title);
    let source_hash = sha256_bytes(raw.as_bytes());
    let evidence_id = format!(
        "ev-{}",
        &sha256_bytes(format!("{path}{source_hash}").as_bytes())[7..19]
    );
    let mut evidence = Map::new();
    evidence.insert("evidence_id".into(), json!(evidence_id));
    evidence.insert("source_path".into(), json!(path));
    evidence.insert("source_hash".into(), json!(source_hash));
    evidence.insert(
        "content_hash".into(),
        json!(sha256_bytes(text.replace("\r\n", "\n").as_bytes())),
    );
    evidence.insert("heading".into(), Value::Null);
    evidence.insert("anchor".into(), Value::Null);
    evidence.insert("excerpt".into(), json!(take_chars(&excerpt, 8192)));
    evidence.insert("source_type".into(), json!(kind));
    evidence.insert("freshness".into(), json!("fresh"));
    evidence.insert("sensitivity".into(), json!(sensitivity));
    if kind == "Decision" {
        for key in [
            "record_status",
            "decision_status",
            "decision_kind",
            "recorded_by",
            "review_status",
            "adoption_mode",
            "impact",
            "source_refs",
            "supersedes",
        ] {
            if let Some(value) = fields.get(key) {
                evidence.insert(key.to_owned(), json!(value));
            }
        }
    }
    Ok(Some((evidence, fields)))
}

fn priority(kind: &str, path: &str) -> usize {
    let lowered = path.to_lowercase();
    if kind == "Decision" {
        if ["/design/", "/docs/adr/", "/decision/", "/decisions/"]
            .iter()
            .any(|part| lowered.contains(part))
            || lowered.ends_with("context.md")
        {
            0
        } else if lowered.contains("/research/") {
            1
        } else if lowered.contains("/issues/") {
            2
        } else {
            3
        }
    } else if lowered.contains("/progress/") || lowered.contains("/issues/") {
        0
    } else if lowered.ends_with("context.md") || lowered.contains("/design/") {
        1
    } else {
        2
    }
}

/// `json.dumps(value, ensure_ascii=False)` (default separators).
fn py_dumps(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => {
            out.push('"');
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{c}' => out.push_str("\\f"),
                    c if (c as u32) < 0x20 => {
                        let _ = write!(out, "\\u{:04x}", c as u32);
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                py_dumps(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                py_dumps(&Value::String(key.clone()), out);
                out.push_str(": ");
                py_dumps(item, out);
            }
            out.push('}');
        }
    }
}

fn packet_bytes(packet: &Value) -> usize {
    let mut text = String::new();
    py_dumps(packet, &mut text);
    text.len()
}

fn evidence_items(packet: &mut Value) -> &mut Vec<Value> {
    match packet.get_mut("evidence") {
        Some(Value::Array(items)) => items,
        _ => unreachable!("packet always has an evidence array"),
    }
}

fn int_input(object: &Map<String, Value>, key: &str) -> Result<i64, OpsError> {
    object
        .get(key)
        .and_then(Value::as_i64)
        .filter(|value| *value >= 0)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a non-negative integer")))
}

#[allow(clippy::too_many_lines)]
fn compile_packet(object: &Map<String, Value>, contract: &Contract) -> R<Value> {
    let request = request_from_json(object.get("request"))?;
    validate_request(&request, contract)?;
    let notes = Notes::from_json(object.get("notes"))?;
    let generated_at = object
        .get("generated_at")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("generated_at must be a string"))?
        .to_owned();
    let duration_ms = int_input(object, "duration_ms")?;
    let deadline_after = match object.get("deadline_after_sources") {
        None | Some(Value::Null) => None,
        Some(_) => Some(usize::try_from(int_input(object, "deadline_after_sources")?).unwrap_or(0)),
    };

    let mut trace: Vec<Value> = Vec::new();
    let mut fallback: Option<String> = None;
    let mut qmd_available = true;
    let discovery = object.get("discovery").and_then(Value::as_object);
    let discovery_seeds = |discovery: &Map<String, Value>| -> Result<Vec<String>, OpsError> {
        string_list(discovery.get("seeds"), "discovery.seeds")
    };
    let mut seeds: Vec<String>;
    if let Some(discovery) = discovery.filter(|d| !d.contains_key("error")) {
        seeds = discovery_seeds(discovery)?;
    } else if request.mode == "graph_only" {
        seeds = Vec::new();
    } else {
        let discovery = discovery.ok_or_else(|| bad("discovery must be an object"))?;
        seeds = discovery_seeds(discovery)?;
        let error = match discovery.get("error") {
            Some(Value::Null) | None => None,
            Some(Value::String(error)) => Some(error.clone()),
            Some(_) => return Err(bad("discovery.error must be a string or null")),
        };
        let reasons = if discovery.contains_key("reason_codes") {
            string_list(discovery.get("reason_codes"), "discovery.reason_codes")?
        } else {
            Vec::new()
        };
        let reason_codes: Vec<String> = error.as_ref().map_or(reasons, |error| vec![error.clone()]);
        trace.push(json!({
            "stage": "discover",
            "input_count": 1,
            "output_count": seeds.len(),
            "duration_ms": 0,
            "reason_codes": reason_codes,
        }));
        if let Some(error) = error {
            qmd_available = false;
            fallback = Some(error.split(':').next().unwrap_or_default().to_owned());
            seeds = manifest_scan(&notes, &request, contract, 12)?;
        }
    }

    let mut selected = seeds.clone();
    let mut relations: Vec<Value> = Vec::new();
    let mut graph_fresh = false;
    let mut limited = false;
    let graph = match object.get("graph") {
        None | Some(Value::Null) => None,
        Some(other) => Some(other),
    };
    if request.mode != "qmd_only" {
        if let Some(graph) = graph {
            let loaded: Result<&Map<String, Value>, String> = match graph {
                Value::Object(map) => match validate_graph(map, true, &notes.source_files()) {
                    Ok(()) => Ok(map),
                    Err(ArtifactError::Contract(error)) => Err(error.code),
                    Err(ArtifactError::Request(message)) => {
                        return Err(Fail::Ops(OpsError::invalid_request(message)));
                    }
                },
                _ => Err("invalid_graph".to_owned()),
            };
            match loaded {
                Ok(map) => {
                    let expansion = graph_expand(map, &seeds, 2, 100, 20)?;
                    limited = expansion.limited;
                    relations = expansion.edges;
                    let mut merged = seeds.clone();
                    merged.extend(expansion.paths);
                    let mut seen = HashSet::new();
                    selected = merged
                        .into_iter()
                        .filter(|path| seen.insert(path.clone()))
                        .collect();
                    graph_fresh = true;
                }
                Err(code) => {
                    fallback = fallback.or(Some(code));
                }
            }
            let reason_codes: Vec<String> = if limited {
                vec!["expansion_limited".to_owned()]
            } else if let (Some(code), false) = (&fallback, graph_fresh) {
                vec![code.clone()]
            } else {
                Vec::new()
            };
            trace.push(json!({
                "stage": "expand",
                "input_count": seeds.len(),
                "output_count": selected.len(),
                "duration_ms": 0,
                "reason_codes": reason_codes,
            }));
        }
    }
    if request.mode == "graph_only" && selected.is_empty() {
        fallback = fallback.or(Some("no_graph_seed".to_owned()));
    }

    let mut accepted: Vec<String> = Vec::new();
    let mut rejected: Vec<&'static str> = Vec::new();
    for path in &selected {
        let (allowed, reason) = path_allowed(path, &request, contract)?;
        if allowed {
            accepted.push(path.clone());
        } else {
            rejected.push(reason);
        }
    }
    let first_index = |path: &str| accepted.iter().position(|item| item == path).unwrap_or(0);
    let mut keyed: Vec<(usize, usize, String)> = accepted
        .iter()
        .map(|path| {
            (
                priority(&request.kind, path),
                first_index(path),
                path.clone(),
            )
        })
        .collect();
    keyed.sort();
    let accepted: Vec<String> = keyed.into_iter().map(|(_, _, path)| path).collect();

    let sensitivity = contract
        .default_sensitivity
        .get(&request.namespace)
        .ok_or_else(|| bad("namespace has no default sensitivity"))?;
    let max_sources = usize::try_from(request.max_sources).unwrap_or(0);
    let mut evidence: Vec<Map<String, Value>> = Vec::new();
    let mut field_values: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (examined, path) in accepted.iter().enumerate() {
        if evidence.len() >= max_sources {
            break;
        }
        if deadline_after.is_some_and(|limit| examined >= limit) {
            fallback = fallback.or(Some("hard_timeout".to_owned()));
            break;
        }
        let Some((item, fields)) = build_evidence(path, &notes, &request.kind, sensitivity)? else {
            continue;
        };
        if request.kind == "Decision" && !decision_scope_allows(&fields, &request.decision_scope) {
            rejected.push("non_serving_decision");
            continue;
        }
        let evidence_id = item
            .get("evidence_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        for (key, value) in &fields.0 {
            field_values
                .entry(key.clone())
                .or_default()
                .push((value.clone(), evidence_id.clone()));
        }
        evidence.push(item);
    }

    let expected_fields: [&str; 4] = if request.kind == "Decision" {
        ["decision", "record_status", "rationale", "alternatives"]
    } else {
        ["source_issue", "run_id", "artifact", "outcome"]
    };
    let mut claims: Vec<Value> = Vec::new();
    for field in expected_fields {
        let values = field_values.get(field).map_or(&[][..], Vec::as_slice);
        let unique: BTreeSet<String> = values
            .iter()
            .map(|(value, _)| collapse_whitespace(value).to_lowercase())
            .collect();
        let status = if values.is_empty() {
            "unresolved"
        } else if unique.len() > 1 {
            "conflicting"
        } else {
            "supported"
        };
        let text = values.first().map_or_else(
            || "not recorded".to_owned(),
            |(value, _)| take_chars(value, 500),
        );
        let mut seen = HashSet::new();
        let refs: Vec<&String> = values
            .iter()
            .map(|(_, reference)| reference)
            .filter(|reference| seen.insert(reference.as_str()))
            .collect();
        claims.push(json!({
            "claim_id": field,
            "claim": format!("{field}: {text}"),
            "support_status": status,
            "evidence_refs": refs,
        }));
    }
    let supported = claims
        .iter()
        .filter(|claim| claim["support_status"] == "supported")
        .count();
    // Python's `if fallback and status != "no_evidence": status = "fallback"
    // if not evidence else status` can never change the status.
    let status = if evidence.is_empty() {
        "no_evidence"
    } else if supported == expected_fields.len() {
        "complete"
    } else {
        "partial"
    };
    let mode_used = if fallback.is_none() {
        request.mode.clone()
    } else if !qmd_available {
        "manifest_scan".to_owned()
    } else {
        "qmd_only".to_owned()
    };
    let rejected_codes: BTreeSet<&str> = rejected.iter().copied().collect();
    trace.push(json!({
        "stage": "filter",
        "input_count": selected.len(),
        "output_count": accepted.len(),
        "duration_ms": 0,
        "reason_codes": rejected_codes,
    }));
    let provenance_complete = evidence.iter().all(|item| {
        item.get("source_hash")
            .and_then(Value::as_str)
            .is_some_and(|hash| !hash.is_empty())
    });
    let relations: Vec<Value> = relations
        .iter()
        .map(|edge| {
            let mut picked = Map::new();
            for key in [
                "edge_id",
                "from_id",
                "to_id",
                "relation_type",
                "origin",
                "review_status",
                "source_path",
                "source_hash",
            ] {
                picked.insert(
                    key.to_owned(),
                    edge.get(key).cloned().unwrap_or(Value::Null),
                );
            }
            Value::Object(picked)
        })
        .collect();
    let mut packet = json!({
        "schema_version": PACKET_SCHEMA,
        "packet_kind": request.kind,
        "status": status,
        "namespace": request.namespace,
        "decision_scope": if request.kind == "Decision" { json!(request.decision_scope) } else { Value::Null },
        "generated_at": generated_at,
        "duration_ms": duration_ms,
        "mode_used": mode_used,
        "fallback_reason": fallback,
        "summary": format!(
            "{} evidence: {}/{} required fields supported",
            request.kind, supported, expected_fields.len()
        ),
        "claims": claims,
        "evidence": evidence.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "relations": relations,
        "trace": { "stages": trace },
        "health": {
            "graph_fresh": graph_fresh,
            "cache_fresh": false,
            "qmd_available": qmd_available,
            "provenance_complete": provenance_complete,
        },
    });
    while packet_bytes(&packet) > MAX_PACKET_BYTES
        && evidence_items(&mut packet).iter().any(|item| {
            item["excerpt"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        })
    {
        for item in evidence_items(&mut packet) {
            let text = item["excerpt"].as_str().unwrap_or_default().to_owned();
            let keep = text.chars().count() / 2;
            item["excerpt"] = json!(take_chars(&text, keep));
        }
        if !truthy(packet.get("fallback_reason")) {
            packet["fallback_reason"] = json!("excerpt_truncated");
        }
    }
    Ok(packet)
}

/// `re.sub(r"\s+", " ", value).strip()`.
fn collapse_whitespace(value: &str) -> String {
    let mut out = String::new();
    let mut in_space = false;
    for c in value.chars() {
        if py_is_space(c) {
            in_space = true;
        } else {
            if in_space {
                out.push(' ');
                in_space = false;
            }
            out.push(c);
        }
    }
    if in_space {
        out.push(' ');
    }
    py_strip(&out).to_owned()
}

// --- Stdio ---------------------------------------------------------------------------------------

fn text_field<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpsError> {
    request
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{key} must be a string")))
}

fn contract_field(request: &Map<String, Value>) -> R<Contract> {
    if let Some(text) = request.get("contract_text") {
        let text = text
            .as_str()
            .ok_or_else(|| bad("contract_text must be a string"))?;
        return load_contract(text);
    }
    Ok(Contract::from_json(request.get("contract").ok_or_else(
        || bad("contract or contract_text is required"),
    )?)?)
}

fn limit_field(request: &Map<String, Value>, key: &str, default: usize) -> Result<usize, OpsError> {
    match request.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .ok_or_else(|| {
                OpsError::invalid_request(format!("{key} must be a non-negative integer"))
            }),
    }
}

fn dispatch(request: &Map<String, Value>) -> R<Value> {
    match text_field(request, "op")? {
        "load_contract" => Ok(load_contract(text_field(request, "text")?)?.to_json()),
        "validate_request" => {
            let contract = contract_field(request)?;
            validate_request(&request_from_json(request.get("request"))?, &contract)?;
            Ok(json!({ "ok": true }))
        }
        "qmd_path" => Ok(json!({ "path": qmd_path(text_field(request, "value")?)? })),
        "path_allowed" => {
            let contract = contract_field(request)?;
            let parsed = request_from_json(request.get("request"))?;
            let (allowed, reason) = path_allowed(text_field(request, "path")?, &parsed, &contract)?;
            Ok(json!({ "allowed": allowed, "reason": reason }))
        }
        "node_serves_default" => {
            let node = request
                .get("node")
                .and_then(Value::as_object)
                .ok_or_else(|| bad("node must be an object"))?;
            Ok(Value::Bool(node_serves_default(node)?))
        }
        "graph_expand" => {
            let graph = request
                .get("graph")
                .and_then(Value::as_object)
                .ok_or_else(|| bad("graph must be an object"))?;
            let seeds = string_list(request.get("seeds"), "seeds")?;
            let expansion = graph_expand(
                graph,
                &seeds,
                limit_field(request, "max_hops", 2)?,
                limit_field(request, "max_nodes", 100)?,
                limit_field(request, "fanout", 20)?,
            )?;
            Ok(json!({
                "paths": expansion.paths,
                "edges": expansion.edges,
                "limited": expansion.limited,
            }))
        }
        "manifest_scan" => {
            let contract = contract_field(request)?;
            let parsed = request_from_json(request.get("request"))?;
            let notes = Notes::from_json(request.get("notes"))?;
            let paths = manifest_scan(
                &notes,
                &parsed,
                &contract,
                limit_field(request, "limit", 12)?,
            )?;
            Ok(json!({ "paths": paths }))
        }
        "split_note" => {
            let split = split_note(text_field(request, "text")?);
            Ok(json!({
                "front": split.front,
                "headings": split.headings.iter().map(|(title, content)| json!([title, content])).collect::<Vec<_>>(),
            }))
        }
        "extract_fields" => Ok(extract_fields(
            text_field(request, "kind")?,
            text_field(request, "text")?,
        )?
        .to_json()),
        "decision_scope_allows" => {
            let fields = request
                .get("fields")
                .and_then(Value::as_object)
                .ok_or_else(|| bad("fields must be an object"))?;
            let mut parsed = Fields::default();
            for (key, value) in fields {
                parsed.set(
                    key,
                    value
                        .as_str()
                        .ok_or_else(|| bad("fields values must be strings"))?
                        .to_owned(),
                );
            }
            Ok(Value::Bool(decision_scope_allows(
                &parsed,
                text_field(request, "scope")?,
            )))
        }
        "compile_packet" => {
            let contract = contract_field(request)?;
            compile_packet(request, &contract)
        }
        other => Err(bad(format!("unknown op: {other}"))),
    }
}

/// Dispatch one stdio request.
///
/// # Errors
///
/// `invalid_request` for an unknown `op` or a missing or mistyped field. An
/// `EvidenceCompilerError` is an `Ok` document in the Python CLI error shape.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be a JSON object"));
    };
    match dispatch(&request) {
        Ok(value) => Ok(value),
        Err(Fail::Evidence(error)) => Ok(error.to_json()),
        Err(Fail::Ops(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(py_splitlines("a\nb"), ["a", "b"]);
        assert_eq!(py_splitlines("a\r\nb\n"), ["a", "b"]);
        assert_eq!(py_splitlines("\n- a\n"), ["", "- a"]);
        assert_eq!(py_splitlines(""), Vec::<&str>::new());
    }

    #[test]
    fn unquote_decodes_runs_and_keeps_bad_escapes() {
        assert_eq!(unquote("a%20b"), "a b");
        assert_eq!(unquote("%E3%81%82"), "あ");
        assert_eq!(unquote("100%"), "100%");
        assert_eq!(unquote("%zz%41"), "%zzA");
        assert_eq!(unquote("%ff"), "\u{fffd}");
    }

    #[test]
    fn stem_matches_pathlib() {
        assert_eq!(file_stem("a/b.c.md"), "b.c");
        assert_eq!(file_stem("a/.md"), ".md");
        assert_eq!(file_stem("a/b."), "b.");
        assert_eq!(file_stem("a/b"), "b");
    }

    #[test]
    fn python_json_length_uses_default_separators() {
        let mut out = String::new();
        py_dumps(&json!({"a": [1, "é\n"], "b": null}), &mut out);
        assert_eq!(out, "{\"a\": [1, \"é\\n\"], \"b\": null}");
    }

    #[test]
    fn collapse_matches_regex_sub_and_strip() {
        assert_eq!(collapse_whitespace("  a \n\t b  "), "a b");
        assert_eq!(collapse_whitespace(""), "");
    }
}
