//! Instruction compaction decision core (unstable).
//!
//! This crate ports the decision surface of the vault's
//! `compact-multica-agent-instructions.py`: the marker constants,
//! `CompactionError`, `sha256_text`, `normalize`, `replace_between`,
//! `replace_productive_block`, `compact_instructions`,
//! `validate_compacted_output` and `select_targets`. Python remains
//! authoritative until a separate owner decision switches a controller.
//!
//! The crate is pure. It reads no file, calls no Multica command, reaches no
//! network and keeps no state: a request carries the texts and policy targets
//! the Python wrapper already loaded. `apply_plan`, `update_instructions`,
//! `atomic_write*`, `restore_snapshot` and `main` stay in Python.
//!
//! A `CompactionError` is a normal result, not a failure of the request: it
//! comes back as `{"ok": false, "error_code": "compaction", "error": ...}`
//! with the Python message. A successful operation returns the bare value the
//! Python function returns.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `OLD_PRODUCTIVE_MARKER`.
pub const OLD_PRODUCTIVE_MARKER: &str = "MANDATORY PRODUCTIVE PROGRESS CONTRACT v1";
/// `OLD_PRODUCTIVE_SHA256`.
pub const OLD_PRODUCTIVE_SHA256: &str =
    "572d2f49c3de9fcd26c0e0a4107bc8a7160b1d2a855cbcc172366ee2e1259f3f";
/// `NEW_PRODUCTIVE_MARKER`.
pub const NEW_PRODUCTIVE_MARKER: &str = "PRODUCTIVE PROGRESS CONTRACT v2";

const EXTENSION_BUNDLE_MARKER: &str = "Extension bundle policy (2026-06-23):";
const MEDIA_BOUNDARY: &str = "\n\nMEDIA ATTACHMENT IDEMPOTENCY RULE";

/// `CompactionError`: the single fail-closed error type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionError(pub String);

type Compaction<T> = Result<T, CompactionError>;

fn fail<T>(message: impl Into<String>) -> Compaction<T> {
    Err(CompactionError(message.into()))
}

/// Python `str.isspace` for one character (`str.strip()` with no argument).
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn py_strip(value: &str) -> &str {
    value.trim_matches(py_space)
}

fn py_rstrip(value: &str) -> &str {
    value.trim_end_matches(py_space)
}

fn py_lstrip(value: &str) -> &str {
    value.trim_start_matches(py_space)
}

/// Python `repr` of a marker string. Markers are plain text; a quote or
/// backslash picks the same quoting Python would.
fn py_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in value.chars() {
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

/// `sha256_text`: SHA-256 of the UTF-8 bytes as lowercase hex.
pub fn sha256_text(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

/// `normalize`: `\r\n` to `\n`, then `strip()`.
pub fn normalize(value: &str) -> String {
    py_strip(&value.replace("\r\n", "\n")).to_owned()
}

fn join_pieces(pieces: [&str; 3]) -> String {
    pieces
        .into_iter()
        .filter(|piece| !piece.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `replace_between`.
pub fn replace_between(
    text: &str,
    start_marker: &str,
    end_marker: &str,
    replacement: &str,
) -> Compaction<String> {
    let Some(start) = text.find(start_marker) else {
        return Ok(text.to_owned());
    };
    let after_start = start + start_marker.len();
    let Some(offset) = text[after_start..].find(end_marker) else {
        return fail(format!(
            "found {} without boundary {}",
            py_repr(start_marker),
            py_repr(end_marker)
        ));
    };
    let end = after_start + offset;
    Ok(join_pieces([
        py_rstrip(&text[..start]),
        py_strip(replacement),
        py_lstrip(&text[end..]),
    ]))
}

/// `replace_productive_block`.
pub fn replace_productive_block(text: &str, productive_brief: &str) -> Compaction<String> {
    let Some(start) = text.find(OLD_PRODUCTIVE_MARKER) else {
        return fail("old productive progress marker is missing");
    };
    let end = text[start..]
        .find(MEDIA_BOUNDARY)
        .map_or(text.len(), |offset| start + offset);
    let old_block = py_rstrip(&text[start..end]);
    if sha256_text(old_block) != OLD_PRODUCTIVE_SHA256 {
        return fail("old productive progress block changed; refusing lossy replacement");
    }
    Ok(join_pieces([
        py_rstrip(&text[..start]),
        py_strip(productive_brief),
        py_lstrip(&text[end..]),
    ]))
}

/// `compact_instructions`.
pub fn compact_instructions(
    source: &str,
    productive_brief: &str,
    pr_brief: &str,
) -> Compaction<String> {
    let mut text = normalize(source);
    if text.contains(NEW_PRODUCTIVE_MARKER) && !text.contains(OLD_PRODUCTIVE_MARKER) {
        return Ok(text);
    }
    text = replace_between(&text, "Operational note:", "Multica spine rule:", "")?;
    text = replace_between(
        &text,
        "PR Link Binding Rule:",
        "Work-agent git safety rule:",
        pr_brief,
    )?;
    text = replace_between(
        &text,
        "Review handoff status rule:",
        OLD_PRODUCTIVE_MARKER,
        "",
    )?;
    text = replace_between(&text, EXTENSION_BUNDLE_MARKER, OLD_PRODUCTIVE_MARKER, "")?;
    text = replace_productive_block(&text, productive_brief)?;
    if text.contains(OLD_PRODUCTIVE_MARKER) || text.contains(EXTENSION_BUNDLE_MARKER) {
        return fail("retired instruction block remained after compaction");
    }
    Ok(normalize(&text))
}

/// `validate_compacted_output`: returns the after-hash.
pub fn validate_compacted_output(
    target: &Map<String, Value>,
    compacted: &str,
    agent_id: &str,
) -> Compaction<String> {
    let after_hash = sha256_text(compacted);
    if target
        .get("expected_after_sha256")
        .and_then(Value::as_str)
        .is_none_or(|expected| expected != after_hash)
    {
        return fail(format!("golden output hash mismatch: {agent_id}"));
    }
    let markers: Option<Vec<&str>> = target
        .get("required_markers")
        .and_then(Value::as_array)
        .filter(|markers| !markers.is_empty())
        .and_then(|markers| {
            markers
                .iter()
                .map(|marker| marker.as_str().filter(|marker| !marker.is_empty()))
                .collect()
        });
    let Some(markers) = markers else {
        return fail(format!("required markers missing from policy: {agent_id}"));
    };
    if let Some(missing) = markers.iter().find(|marker| !compacted.contains(**marker)) {
        return fail(format!(
            "domain invariant missing for {agent_id}: {missing}"
        ));
    }
    Ok(after_hash)
}

/// `str(target.get("agent_id") or "")` and `str(target.get("agent_id"))`.
fn agent_id_of(target: &Value, missing: &str) -> Result<String, OpsError> {
    match target.get("agent_id") {
        None | Some(Value::Null) => Ok(missing.to_owned()),
        Some(Value::String(id)) => Ok(id.clone()),
        Some(_) => Err(OpsError::invalid_request(
            "targets[].agent_id must be a string or null",
        )),
    }
}

/// `select_targets`: the selection keeps the policy order of `targets`.
pub fn select_targets(
    targets: &[Value],
    include_ids: &[String],
    exclude_ids: &[String],
) -> Result<Compaction<Vec<Value>>, OpsError> {
    if !include_ids.is_empty() && !exclude_ids.is_empty() {
        return Ok(fail(
            "--agent-id and --exclude-agent-id are mutually exclusive",
        ));
    }
    let mut known = Vec::new();
    for target in targets {
        known.push(agent_id_of(target, "")?);
    }
    let mut unknown: Vec<&String> = include_ids
        .iter()
        .chain(exclude_ids)
        .filter(|id| !known.contains(id))
        .collect();
    unknown.sort();
    if let Some(first) = unknown.first() {
        return Ok(fail(format!(
            "agent id is not in compaction policy: {first}"
        )));
    }
    let mut selected = Vec::new();
    for target in targets {
        let id = agent_id_of(target, "None")?;
        if (include_ids.is_empty() || include_ids.contains(&id)) && !exclude_ids.contains(&id) {
            selected.push(target.clone());
        }
    }
    if selected.is_empty() {
        return Ok(fail("target filter selected no agents"));
    }
    Ok(Ok(selected))
}

fn invalid(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

fn str_field<'a>(request: &'a Value, name: &str) -> Result<&'a str, OpsError> {
    request
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{name} must be a string")))
}

fn id_list(request: &Value, name: &str) -> Result<Vec<String>, OpsError> {
    match request.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid(format!("{name} must be an array of strings")))
            })
            .collect(),
        Some(_) => Err(invalid(format!("{name} must be an array of strings"))),
    }
}

fn outcome(result: Compaction<Value>) -> Value {
    match result {
        Ok(value) => value,
        Err(CompactionError(message)) => {
            json!({ "ok": false, "error_code": "compaction", "error": message })
        }
    }
}

/// Stdio handler: dispatches on the request's `op` string.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("request must carry an op string"))?;
    match op {
        "sha256_text" => Ok(json!(sha256_text(str_field(&request, "text")?))),
        "normalize" => Ok(json!(normalize(str_field(&request, "text")?))),
        "replace_between" => Ok(outcome(
            replace_between(
                str_field(&request, "text")?,
                str_field(&request, "start_marker")?,
                str_field(&request, "end_marker")?,
                str_field(&request, "replacement")?,
            )
            .map(Value::String),
        )),
        "replace_productive_block" => Ok(outcome(
            replace_productive_block(
                str_field(&request, "text")?,
                str_field(&request, "productive_brief")?,
            )
            .map(Value::String),
        )),
        "compact_instructions" => Ok(outcome(
            compact_instructions(
                str_field(&request, "source")?,
                str_field(&request, "productive_brief")?,
                str_field(&request, "pr_brief")?,
            )
            .map(Value::String),
        )),
        "validate_compacted_output" => {
            let target = request
                .get("target")
                .and_then(Value::as_object)
                .ok_or_else(|| invalid("target must be an object"))?;
            Ok(outcome(
                validate_compacted_output(
                    target,
                    str_field(&request, "compacted")?,
                    str_field(&request, "agent_id")?,
                )
                .map(Value::String),
            ))
        }
        "select_targets" => {
            let targets = request
                .get("targets")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("targets must be an array"))?;
            if targets.iter().any(|target| !target.is_object()) {
                return Err(invalid("targets must be an array of objects"));
            }
            let include_ids = id_list(&request, "include_ids")?;
            let exclude_ids = id_list(&request, "exclude_ids")?;
            Ok(outcome(
                select_targets(targets, &include_ids, &exclude_ids)?.map(Value::Array),
            ))
        }
        other => Err(invalid(format!("unknown op: {other}"))),
    }
}
