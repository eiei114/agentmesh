//! Qoder patch response parser and usability classifier (unstable).
//!
//! This crate ports the pure core of the vault's `qoder-patch.py`: `BEGIN`,
//! `END`, `FIELDS`, `SHA_LINE`, `FENCE`, `comment_text`, `parse`, `latest` and
//! `usable_reasons`. Python remains authoritative until a separate owner
//! decision switches the workflow.
//!
//! The crate is pure. It reads no file, runs no `git` or `multica` command and
//! reaches no network: a request carries the response text or the comments
//! array the vault wrapper already fetched. Branch adoption, `git apply
//! --3way`, hash verification against a checkout and Multica comment reads stay
//! in the wrapper.
//!
//! The Python module matches with `re`. Those patterns are reproduced by hand
//! (no regex dependency), including the behaviours that are easy to lose:
//! `\s` crosses newlines, so `FIELD:` followed by a line break takes its value
//! from the next non-blank line, and the `FILE_SHA256` section ends at the
//! first line that looks like an uppercase `KEY:` heading.

use std::cmp::Ordering;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// `BEGIN`: opens the patch block.
const BEGIN: &str = "QODER_PATCH_BEGIN";
/// `END`: closes the patch block.
const END: &str = "QODER_PATCH_END";
/// `FIELDS`, in module order.
const FIELDS: [&str; 7] = [
    "QODER_RESULT",
    "REPOSITORY",
    "BASE_BRANCH",
    "BASE_SHA",
    "BRANCH",
    "HEAD_SHA",
    "PR_URL",
];

const MALFORMED: &str = "request must be a JSON object";

/// Python's `str.isspace()` (and `\s` for `str` patterns): Rust's
/// `char::is_whitespace` plus the separators `\x1c`-`\x1f`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

fn skip_spaces(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && is_space(chars[i]) {
        i += 1;
    }
    i
}

fn is_line_end(chars: &[char], i: usize) -> bool {
    i == chars.len() || chars[i] == '\n'
}

fn is_line_start(chars: &[char], i: usize) -> bool {
    i == 0 || chars[i - 1] == '\n'
}

fn starts_with_at(chars: &[char], i: usize, literal: &str) -> Option<usize> {
    let mut at = i;
    for expected in literal.chars() {
        if chars.get(at) != Some(&expected) {
            return None;
        }
        at += 1;
    }
    Some(at)
}

/// `re.search(rf"^\s*\**{field}\**\s*:\s*`?([^`\n]+?)`?\s*$", head, re.M)`,
/// returning the stripped capture.
fn field_value(head: &[char], field: &str) -> Option<String> {
    (0..=head.len())
        .filter(|&p| is_line_start(head, p))
        .find_map(|p| field_value_at(head, p, field))
}

fn field_value_at(head: &[char], p: usize, field: &str) -> Option<String> {
    let mut i = skip_spaces(head, p);
    while head.get(i) == Some(&'*') {
        i += 1;
    }
    i = starts_with_at(head, i, field)?;
    while head.get(i) == Some(&'*') {
        i += 1;
    }
    i = skip_spaces(head, i);
    if head.get(i) != Some(&':') {
        return None;
    }
    let after_colon = i + 1;
    let spaces = skip_spaces(head, after_colon) - after_colon;
    // Backtrack in the regex's order: greedy `\s*`, optional opening backtick,
    // lazy capture, optional closing backtick, greedy `\s*`, then `$`.
    for leading in (0..=spaces).rev() {
        let start = after_colon + leading;
        for open_tick in [true, false] {
            if open_tick && head.get(start) != Some(&'`') {
                continue;
            }
            let capture_start = start + usize::from(open_tick);
            let mut capture_end = capture_start;
            while capture_end < head.len() && !matches!(head[capture_end], '`' | '\n') {
                capture_end += 1;
                for close_tick in [true, false] {
                    if close_tick && head.get(capture_end) != Some(&'`') {
                        continue;
                    }
                    let after = capture_end + usize::from(close_tick);
                    let trailing = skip_spaces(head, after) - after;
                    if (0..=trailing).any(|extra| is_line_end(head, after + extra)) {
                        let capture: String = head[capture_start..capture_end].iter().collect();
                        return Some(py_strip(&capture).to_string());
                    }
                }
            }
        }
    }
    None
}

/// `^\s*[A-Z_]+\s*:` anchored at `e`, which must be a line start.
fn heading_at(chars: &[char], e: usize) -> bool {
    if !is_line_start(chars, e) {
        return false;
    }
    let mut i = skip_spaces(chars, e);
    let name_start = i;
    while i < chars.len() && (chars[i].is_ascii_uppercase() || chars[i] == '_') {
        i += 1;
    }
    if i == name_start {
        return false;
    }
    i = skip_spaces(chars, i);
    chars.get(i) == Some(&':')
}

/// `re.search(r"^\s*FILE_SHA256\s*:\s*$(.*?)(?=^\s*[A-Z_]+\s*:|\Z)", head,
/// re.M | re.S)`, returning group 1.
fn file_sha256_section(head: &[char]) -> Option<String> {
    for p in (0..=head.len()).filter(|&p| is_line_start(head, p)) {
        let mut i = skip_spaces(head, p);
        let Some(next) = starts_with_at(head, i, "FILE_SHA256") else {
            continue;
        };
        i = skip_spaces(head, next);
        if head.get(i) != Some(&':') {
            continue;
        }
        let after_colon = i + 1;
        let spaces_end = skip_spaces(head, after_colon);
        // Greedy `\s*` backs off until `$` holds.
        let Some(content_start) = (after_colon..=spaces_end)
            .rev()
            .find(|&r| is_line_end(head, r))
        else {
            continue;
        };
        let content_end = (content_start..=head.len())
            .find(|&e| e == head.len() || heading_at(head, e))
            .unwrap_or(head.len());
        return Some(head[content_start..content_end].iter().collect());
    }
    None
}

/// `str.splitlines()` separators, without the empty pieces Python would keep
/// (they never match `SHA_LINE`).
fn py_split_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| {
        matches!(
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
        )
    })
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.chars().count() == length
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// `SHA_LINE.match(line)`: `^([0-9a-f]{64})\s+\*?(.+?)\s*$`.
fn sha_line(line: &str) -> Option<(String, String)> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() < 65 || !is_lower_hex(&chars[..64].iter().collect::<String>(), 64) {
        return None;
    }
    if !is_space(chars[64]) {
        return None;
    }
    let mut rest = skip_spaces(&chars, 64);
    if chars.get(rest) == Some(&'*') && rest + 1 < chars.len() {
        rest += 1;
    }
    let name: String = chars[rest..].iter().collect();
    let name = name.trim_end_matches(is_space);
    if name.is_empty() {
        return None;
    }
    Some((chars[..64].iter().collect(), name.to_string()))
}

/// `FENCE.match(line)`: `^\s*(```|~~~)[\w-]*\s*$`.
fn is_fence(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let i = skip_spaces(&chars, 0);
    let Some(mut i) = starts_with_at(&chars, i, "```").or_else(|| starts_with_at(&chars, i, "~~~"))
    else {
        return false;
    };
    while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '-')) {
        i += 1;
    }
    skip_spaces(&chars, i) == chars.len()
}

/// `parse`: one Qoder final response. `None` when it carries no patch markers.
#[must_use]
pub fn parse(text: &str) -> Option<Map<String, Value>> {
    let text = text.replace("\r\n", "\n");
    let (head, rest) = text.split_once(BEGIN)?;
    let (body, closed) = match rest.split_once(END) {
        Some((body, _)) => (body, true),
        None => (rest, false),
    };
    let head_chars: Vec<char> = head.chars().collect();

    let mut out = Map::new();
    out.insert("closed".to_string(), json!(closed));
    for field in FIELDS {
        out.insert(
            field.to_lowercase(),
            field_value(&head_chars, field).map_or(Value::Null, Value::String),
        );
    }

    let mut shas = Map::new();
    if let Some(section) = file_sha256_section(&head_chars) {
        for line in py_split_lines(&section) {
            let line = py_strip(line).trim_matches('`');
            if let Some((hash, name)) = sha_line(line) {
                shas.insert(name, Value::String(hash));
            }
        }
    }
    out.insert("file_sha256".to_string(), Value::Object(shas));

    let mut lines: Vec<&str> = body.split('\n').collect();
    while lines.first().is_some_and(|line| py_strip(line).is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| py_strip(line).is_empty()) {
        lines.pop();
    }
    if lines.first().is_some_and(|line| is_fence(line)) {
        lines.remove(0);
    }
    if lines.last().is_some_and(|line| is_fence(line)) {
        lines.pop();
    }
    let patch = lines.join("\n");
    let patch = if patch.is_empty() {
        patch
    } else {
        format!("{patch}\n")
    };
    out.insert("patch".to_string(), Value::String(patch));

    for key in ["branch", "head_sha", "pr_url"] {
        let absent = out
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(|value| matches!(value.to_lowercase().as_str(), "none" | "n/a" | "-" | ""));
        if absent {
            out.insert(key.to_string(), Value::Null);
        }
    }
    let pushed = out
        .get("branch")
        .and_then(Value::as_str)
        .is_some_and(|branch| !branch.is_empty())
        && out
            .get("head_sha")
            .and_then(Value::as_str)
            .is_some_and(|sha| is_lower_hex(sha, 40));
    out.insert("pushed".to_string(), json!(pushed));
    Some(out)
}

/// Python truthiness of a JSON value.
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

/// `str(value)` for the scalar shapes a comment field can carry.
fn py_str(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_string()),
        Value::Bool(true) => Ok("True".to_string()),
        Value::Bool(false) => Ok("False".to_string()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(match number.as_f64() {
            Some(float) if number.is_f64() => format!("{float:?}"),
            _ => number.to_string(),
        }),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(
            "comment fields must be strings, numbers or booleans",
        )),
    }
}

/// `value or ""` stringified: falsy values become the empty string.
fn text_or_empty(value: Option<&Value>) -> Result<String, OpsError> {
    match value {
        Some(value) if truthy(value) => py_str(value),
        _ => Ok(String::new()),
    }
}

/// `comment_text`: `content` when truthy, else `body`, else empty.
fn comment_text(comment: &Map<String, Value>) -> Result<String, OpsError> {
    match comment.get("content").filter(|value| truthy(value)) {
        Some(content) => py_str(content),
        None => text_or_empty(comment.get("body")),
    }
}

/// `latest`: the newest comment, by stringified `created_at`, that parses.
///
/// # Errors
/// A comment that is not an object, or whose `content`, `body` or
/// `created_at` is an array or object, is an invalid request.
pub fn latest(comments: &[Value]) -> Result<Option<Map<String, Value>>, OpsError> {
    let mut keyed = Vec::with_capacity(comments.len());
    for comment in comments {
        let object = comment
            .as_object()
            .ok_or_else(|| OpsError::invalid_request("comments must be objects"))?;
        keyed.push((text_or_empty(object.get("created_at"))?, object));
    }
    keyed.sort_by(|a, b| -> Ordering { a.0.cmp(&b.0) });
    for (_, comment) in keyed.into_iter().rev() {
        if let Some(mut parsed) = parse(&comment_text(comment)?) {
            parsed.insert(
                "comment_id".to_string(),
                comment.get("id").cloned().unwrap_or(Value::Null),
            );
            parsed.insert(
                "comment_at".to_string(),
                comment.get("created_at").cloned().unwrap_or(Value::Null),
            );
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}

fn optional_text<'a>(
    parsed: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OpsError> {
    match parsed.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "parsed.{key} must be a string or null"
        ))),
    }
}

/// `usable_reasons`, in Python order.
///
/// # Errors
/// `qoder_result`, `base_sha` and `patch` must be strings or null.
pub fn usable_reasons(parsed: Option<&Map<String, Value>>) -> Result<Vec<String>, OpsError> {
    let Some(parsed) = parsed else {
        return Ok(vec!["no_qoder_patch_comment".to_string()]);
    };
    let mut reasons = Vec::new();
    let qoder_result = optional_text(parsed, "qoder_result")?;
    if qoder_result.unwrap_or("").to_lowercase() != "success" {
        reasons.push(format!("qoder_result:{}", qoder_result.unwrap_or("None")));
    }
    if !parsed.get("closed").is_some_and(truthy) {
        reasons.push("patch_not_closed".to_string());
    }
    if parsed.get("pushed").is_some_and(truthy) {
        // The branch itself is the deliverable; the patch is optional.
    } else {
        let patch = optional_text(parsed, "patch")?.unwrap_or("");
        if py_strip(patch).is_empty() {
            reasons.push("empty_patch".to_string());
        } else if !patch.contains("diff --git ") {
            reasons.push("not_a_git_diff".to_string());
        }
    }
    if !optional_text(parsed, "base_sha")?.is_some_and(|sha| is_lower_hex(sha, 40)) {
        reasons.push("missing_base_sha".to_string());
    }
    Ok(reasons)
}

fn comments_of(object: &Map<String, Value>) -> Result<&Vec<Value>, OpsError> {
    object
        .get("comments")
        .and_then(Value::as_array)
        .ok_or_else(|| OpsError::invalid_request("comments must be an array"))
}

/// Handle one stdio request.
///
/// Every request is an object with an `op` string; the operation table is in
/// the crate `README.md`.
///
/// # Errors
/// A request outside the input shape is an `invalid_request`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(MALFORMED))?;
    let op = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "parse" => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| OpsError::invalid_request("text must be a string"))?;
            Ok(parse(text).map_or(Value::Null, Value::Object))
        }
        "latest" => {
            let found = latest(comments_of(object)?)?;
            Ok(found.map_or(Value::Null, Value::Object))
        }
        "usable_reasons" => {
            let parsed = match object.get("parsed") {
                Some(Value::Null) => None,
                Some(Value::Object(map)) => Some(map),
                _ => {
                    return Err(OpsError::invalid_request(
                        "parsed must be an object or null",
                    ));
                }
            };
            Ok(json!(usable_reasons(parsed)?))
        }
        "evaluate_latest" => {
            let found = latest(comments_of(object)?)?;
            let reasons = usable_reasons(found.as_ref())?;
            Ok(json!({
                "parsed": found.map_or(Value::Null, Value::Object),
                "reasons": reasons,
                "usable": reasons.is_empty(),
            }))
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}
