//! Consumed-publication receipt guards over already-read documents.
//!
//! Port of the deterministic guard chain in the vault's
//! `published-source-reconciliation.py`. Python stays the authority; this crate
//! reads no receipt, ledger or authority file, shells out to nothing, writes
//! nothing, and cannot publish, grant merge permission, create a ledger or
//! authorize an OPEN PR. Every input arrives already loaded in the request, and
//! a reason string is a refusal to close a source, never an authorization.
//!
//! The request carries exactly what the Python functions read:
//!
//! | field | Python source |
//! | --- | --- |
//! | `issue` | `multica issue get` metadata document |
//! | `prs` | the source's pull-request list |
//! | `receipt` | `Registry/consumed-publications/<source>.json` |
//! | `ledger` | the canonical `verified-delivery.jsonl` and its authority file |
//!
//! A document that the wrapper could not load for the Python guard (symlink,
//! not a regular file, over the size bound, not JSON, not decodable) is
//! `{"available": false}`. Availability is decided by the wrapper; the guard
//! only maps it to the Python reason string.

use agentmesh_ops_kit::OpsError;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Issue metadata key holding the SHA-256 of the registered receipt.
pub const RECEIPT_KEY: &str = "consumed_publication_receipt_sha256";
/// Ledger authority file name inside the state directory.
pub const AUTHORITY_FILE: &str = "verified-delivery-authority.json";
/// Largest receipt document the Python guard accepts.
pub const MAX_RECEIPT_BYTES: u64 = 32 * 1024;
/// Largest canonical ledger the Python guard accepts.
pub const MAX_LEDGER_BYTES: u64 = 16 * 1024 * 1024;

/// The exact receipt key set (`RECEIPT_FIELDS`).
pub const RECEIPT_FIELDS: [&str; 11] = [
    "schema_version",
    "kind",
    "source_id",
    "project_id",
    "pr_url",
    "head",
    "merge_commit",
    "repo_node_id",
    "approval_ref",
    "publication_verified",
    "reconciliation_only",
];

/// One document the Python guard would have read with `_json_file`.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentSource {
    /// Whether the wrapper loaded a regular, in-bound, JSON document.
    pub available: bool,
    /// The parsed document. Only read when `available` is true.
    pub document: Value,
}

impl DocumentSource {
    /// A document that could not be loaded.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self {
            available: false,
            document: Value::Null,
        }
    }

    /// A loaded document.
    #[must_use]
    pub const fn loaded(document: Value) -> Self {
        Self {
            available: true,
            document,
        }
    }
}

/// The canonical ledger and its authority file, already inspected.
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerFacts {
    /// The ledger is a regular, non-symlink file with `0 < size <= 16 MiB`.
    pub available: bool,
    /// Both the ledger file and its directory are writable.
    pub writable: bool,
    /// Decoded UTF-8 ledger contents; `None` when the bytes were not UTF-8.
    pub text: Option<String>,
    /// The host the authority file must name (`socket.gethostname()`).
    pub host: String,
    /// The resolved ledger path the authority file must name.
    pub path: String,
    /// The authority document.
    pub authority: DocumentSource,
}

impl LedgerFacts {
    /// A ledger the wrapper could not find.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self {
            available: false,
            writable: false,
            text: None,
            host: String::new(),
            path: String::new(),
            authority: DocumentSource::unavailable(),
        }
    }
}

/// Python `json.dumps(value, sort_keys=True, separators=(",", ":"),
/// ensure_ascii=False)` then SHA-256, hex encoded.
///
/// `serde_json` sorts object keys and leaves non-ASCII unescaped, so the
/// canonical text is the Python one for the strings, integers, booleans and
/// `null` a receipt carries. Float formatting differs from Python outside
/// ordinary magnitudes; receipts and issues do not put floats in a digest.
#[must_use]
pub fn digest(value: &Value) -> String {
    let canonical = serde_json::to_string(value).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    hex::encode(hasher.finalize())
}

/// Python `all_merged`: at least one PR, every one `MERGED` and `merged`.
///
/// `link_state` is compared as `str(value).lower()`, so only a string can match
/// `merged`; a missing or `null` link state does not.
#[must_use]
pub fn all_merged(prs: &[Value]) -> bool {
    if prs.is_empty() {
        return false;
    }
    prs.iter().all(|pr| {
        let Some(pr) = pr.as_object() else {
            return false;
        };
        pr.get("state") == Some(&Value::String("MERGED".to_owned()))
            && matches!(pr.get("link_state"), Some(Value::String(link)) if link.to_lowercase() == "merged")
    })
}

// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

// Python `==` between two JSON values: booleans are numbers, whose order in an
// object is irrelevant, and different types are never equal.
fn py_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::String(left), Value::String(right)) => left == right,
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| py_eq(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| right.get(key).is_some_and(|right| py_eq(value, right)))
        }
        _ if number_like(left) && number_like(right) => numeric_eq(left, right),
        _ => false,
    }
}

fn number_like(value: &Value) -> bool {
    matches!(value, Value::Number(_) | Value::Bool(_))
}

fn exact_integer(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(flag) => Some(i128::from(*flag)),
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from)),
        _ => None,
    }
}

fn exact_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn numeric_eq(left: &Value, right: &Value) -> bool {
    match (exact_integer(left), exact_integer(right)) {
        (Some(left), Some(right)) => left == right,
        _ => match (exact_float(left), exact_float(right)) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        },
    }
}

// Python `str.isspace()` is the Unicode `White_Space` property plus the ASCII
// information separators `U+001C`-`U+001F`; `char::is_whitespace` covers only
// the former, so a plain `trim` would read a control-only string as non-blank.
fn python_isspace(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

// Python `text.strip()`: trim exactly the characters `str.isspace()` accepts.
fn python_strip(text: &str) -> &str {
    text.trim_matches(python_isspace)
}

// Python `parse_metadata_value`.
fn parse_metadata_value(value: &Value) -> Value {
    let Value::String(text) = value else {
        return value.clone();
    };
    let trimmed = python_strip(text);
    if trimmed.is_empty() {
        return Value::String(trimmed.to_owned());
    }
    match trimmed {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    let quoted = trimmed.starts_with('"') && trimmed.ends_with('"');
    let structured = trimmed.starts_with('[') || trimmed.starts_with('{');
    if quoted || structured {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            return parsed;
        }
    }
    value.clone()
}

// Python `metadata(issue, key, default)`: the native `issue` envelope is
// unwrapped, then a string-encoded metadata map is parsed.
fn metadata(issue: &Value, key: &str, default: Value) -> Value {
    let mut source = issue;
    if let Some(inner) = issue.get("issue") {
        if inner.is_object() {
            source = inner;
        }
    }
    let raw_metadata = parse_metadata_value(source.get("metadata").unwrap_or(&Value::Null));
    let Some(fields) = raw_metadata.as_object() else {
        return default;
    };
    match fields.get(key) {
        Some(raw) => parse_metadata_value(raw),
        None => default,
    }
}

// A Python regex `fullmatch` over `str(value)`: a string is matched as is, and
// an integer through its decimal form. Every other value's `str()` contains a
// character the patterns exclude.
fn pattern_matches(value: &Value, pattern: fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => pattern(text),
        Value::Number(number) if number.is_i64() || number.is_u64() => pattern(&number.to_string()),
        _ => false,
    }
}

fn is_sha(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    let offsets = [8, 4, 4, 4, 12];
    groups.len() == offsets.len()
        && groups
            .iter()
            .zip(offsets)
            .all(|(group, width)| group.len() == width && is_digest_like(group))
}

fn is_digest_like(group: &str) -> bool {
    group
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

// Python `str.splitlines()`: every Unicode line boundary, no trailing empty
// line, and an empty string has no lines.
fn splitlines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let boundary = match ch {
            '\n' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => true,
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                true
            }
            _ => false,
        };
        if boundary {
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn take_digits(bytes: &[u8], cursor: &mut usize, width: usize) -> Option<u32> {
    let end = cursor.checked_add(width)?;
    let slice = bytes.get(*cursor..end)?;
    if !slice.iter().all(u8::is_ascii_digit) {
        return None;
    }
    *cursor = end;
    Some(
        slice
            .iter()
            .fold(0_u32, |total, byte| total * 10 + u32::from(byte - b'0')),
    )
}

fn take_literal(bytes: &[u8], cursor: &mut usize, expected: u8) -> Option<()> {
    if bytes.get(*cursor) == Some(&expected) {
        *cursor += 1;
        Some(())
    } else {
        None
    }
}

// The ledger row timestamp must be an offset-bearing ISO 8601 value, because
// `datetime.fromisoformat(...).tzinfo is None` makes the row invalid. This
// accepts the extended form the ledger writes: `YYYY-MM-DD[T ]HH:MM[:SS[.ffffff]]`
// followed by `Z` or a `+HH:MM[:SS]` / `+HHMM` / `+HH` offset, and it rejects the
// same days Python rejects: a 31st in a 30-day month and a February 29th in a
// common year are `canonical_delivery_ledger_invalid`, never a pass. Only the
// uppercase `Z` counts, because Python only replaces `"Z"` before
// `fromisoformat` and a lowercase `z` raises. Forms `fromisoformat` also takes
// but the ledger never writes (basic `YYYYMMDDT...`, week dates, an hour-only
// time, `24:00`, a separator other than `T`/`t`/space, an offset minute of `60`,
// a comma fraction) stay out of scope and read as invalid, which refuses rather
// than allows.
const fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap_year(year) => 29,
        _ => 28,
    }
}

fn ledger_timestamp_ok(text: &str) -> bool {
    offset_timestamp(text.as_bytes()).is_some()
}

fn offset_timestamp(bytes: &[u8]) -> Option<()> {
    let mut cursor = 0;
    let year = take_digits(bytes, &mut cursor, 4)?;
    if year == 0 {
        return None;
    }
    take_literal(bytes, &mut cursor, b'-')?;
    let month = take_digits(bytes, &mut cursor, 2)?;
    if !(1..=12).contains(&month) {
        return None;
    }
    take_literal(bytes, &mut cursor, b'-')?;
    let day = take_digits(bytes, &mut cursor, 2)?;
    if day == 0 || day > days_in_month(year, month) {
        return None;
    }
    match bytes.get(cursor)? {
        b'T' | b't' | b' ' => cursor += 1,
        _ => return None,
    }
    let hour = take_digits(bytes, &mut cursor, 2)?;
    if hour > 23 {
        return None;
    }
    take_literal(bytes, &mut cursor, b':')?;
    let minute = take_digits(bytes, &mut cursor, 2)?;
    if minute > 59 {
        return None;
    }
    if bytes.get(cursor) == Some(&b':') {
        cursor += 1;
        let second = take_digits(bytes, &mut cursor, 2)?;
        if second > 59 {
            return None;
        }
        if bytes.get(cursor) == Some(&b'.') {
            cursor += 1;
            let start = cursor;
            while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            if cursor == start {
                return None;
            }
        }
    }
    match bytes.get(cursor)? {
        b'Z' => cursor += 1,
        b'+' | b'-' => {
            cursor += 1;
            let offset_hour = take_digits(bytes, &mut cursor, 2)?;
            if offset_hour > 23 {
                return None;
            }
            match bytes.get(cursor) {
                Some(b':') => {
                    cursor += 1;
                    let offset_minute = take_digits(bytes, &mut cursor, 2)?;
                    if offset_minute > 59 {
                        return None;
                    }
                    if bytes.get(cursor) == Some(&b':') {
                        cursor += 1;
                        let offset_second = take_digits(bytes, &mut cursor, 2)?;
                        if offset_second > 59 {
                            return None;
                        }
                    }
                }
                Some(byte) if byte.is_ascii_digit() => {
                    let offset_minute = take_digits(bytes, &mut cursor, 2)?;
                    if offset_minute > 59 {
                        return None;
                    }
                    if bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                        let offset_second = take_digits(bytes, &mut cursor, 2)?;
                        if offset_second > 59 {
                            return None;
                        }
                    }
                }
                _ => {}
            }
        }
        _ => return None,
    }
    (cursor == bytes.len()).then_some(())
}

/// Require a host-bound, verified prefix of the existing append-only ledger.
///
/// Mirrors `ledger_reason` with the file read replaced by the supplied facts.
/// Neither a missing ledger, an empty replacement, an unwritable file, a
/// mismatching authority document, nor a broken prefix is continuity.
#[must_use]
pub fn ledger_reason(ledger: &LedgerFacts, source: &Value, head: &Value) -> Option<String> {
    if !ledger.available {
        return Some("canonical_delivery_ledger_unavailable".to_owned());
    }
    if !ledger.writable {
        return Some("canonical_delivery_ledger_readonly".to_owned());
    }
    if !ledger.authority.available {
        return Some("canonical_delivery_ledger_authority_unavailable".to_owned());
    }
    let Some(owner) = ledger.authority.document.as_object() else {
        return Some("canonical_delivery_ledger_owner_mismatch".to_owned());
    };
    let owner_ok = py_eq(
        owner.get("schema_version").unwrap_or(&Value::Null),
        &Value::from(1),
    ) && owner.get("continuity_verified") == Some(&Value::Bool(true))
        && matches!(owner.get("host"), Some(Value::String(host)) if host == &ledger.host)
        && matches!(owner.get("ledger_path"), Some(Value::String(path)) if path == &ledger.path);
    if !owner_ok {
        return Some("canonical_delivery_ledger_owner_mismatch".to_owned());
    }
    let Some(text) = ledger.text.as_deref() else {
        return Some("canonical_delivery_ledger_invalid".to_owned());
    };
    let data = text.as_bytes();
    let prefix_bytes = owner.get("prefix_bytes").and_then(|size| {
        if size.is_boolean() {
            return None;
        }
        size.as_u64()
    });
    let prefix_hash = match owner.get("prefix_sha256") {
        Some(Value::String(digest)) if is_digest(digest) => digest.as_str(),
        _ => "",
    };
    let continuity_ok = prefix_bytes.is_some_and(|size| {
        let size = usize::try_from(size).ok();
        size.is_some_and(|size| {
            0 < size
                && size <= data.len()
                && !prefix_hash.is_empty()
                && data.get(size - 1) == Some(&b'\n')
                && data.last() == Some(&b'\n')
                && digest_bytes(&data[..size]) == prefix_hash
        })
    });
    if !continuity_ok {
        return Some("canonical_delivery_ledger_continuity_mismatch".to_owned());
    }
    for line in splitlines(text) {
        let Ok(row) = serde_json::from_str::<Value>(&line) else {
            return Some("canonical_delivery_ledger_invalid".to_owned());
        };
        let Some(row) = row.as_object() else {
            return Some("canonical_delivery_ledger_invalid".to_owned());
        };
        let issue_id = row.get("issue_id");
        let issue_ok = issue_id.is_some_and(truthy);
        let stage_ok = matches!(
            row.get("stage"),
            Some(Value::String(stage)) if stage == "reviewed" || stage == "done"
        );
        let sha_ok = pattern_matches(
            row.get("sha").unwrap_or(&Value::String(String::new())),
            is_sha,
        );
        let at_ok = matches!(row.get("at"), Some(Value::String(at)) if ledger_timestamp_ok(at));
        if !issue_ok || !stage_ok || !sha_ok || !at_ok {
            return Some("canonical_delivery_ledger_invalid".to_owned());
        }
        let conflicts = py_eq(issue_id.unwrap_or(&Value::Null), source)
            && row.get("stage") == Some(&Value::String("done".to_owned()))
            && !py_eq(row.get("sha").unwrap_or(&Value::Null), head);
        if conflicts {
            return Some("canonical_delivery_ledger_source_conflict".to_owned());
        }
    }
    None
}

fn digest_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Allow bookkeeping only; the caller still runs every normal quality guard.
///
/// Mirrors `guard_reason` with the receipt and ledger file reads replaced by the
/// supplied facts. `None` means the guard chain found no reason to refuse.
#[must_use]
pub fn guard_reason(
    issue: &Value,
    prs: &[Value],
    receipt: &DocumentSource,
    ledger: &LedgerFacts,
) -> Option<String> {
    let odd = |reason: &str| Some(reason.to_owned());
    let source_field = issue.get("id").unwrap_or(&Value::Null);
    let source_ok = matches!(source_field, Value::String(source) if is_uuid(source));
    let wanted = metadata(issue, RECEIPT_KEY, Value::Null);
    let wanted_ok = matches!(&wanted, Value::String(digest) if is_digest(digest));
    if !source_ok || !wanted_ok {
        return odd("consumed_publication_receipt_invalid");
    }
    let Some(source) = source_field.as_str() else {
        return odd("consumed_publication_receipt_invalid");
    };
    if !receipt.available {
        return odd("consumed_publication_receipt_unavailable");
    }
    let Some(document) = receipt.document.as_object() else {
        return odd("consumed_publication_receipt_mismatch");
    };
    let field_set_matches = document.len() == RECEIPT_FIELDS.len()
        && RECEIPT_FIELDS
            .iter()
            .all(|field| document.contains_key(*field));
    if !field_set_matches
        || digest(&receipt.document) != wanted.as_str().unwrap_or_default()
        || !py_eq(
            document.get("schema_version").unwrap_or(&Value::Null),
            &Value::from(1),
        )
        || document.get("kind") != Some(&Value::String("consumed_publication".to_owned()))
        || document.get("source_id") != Some(&Value::String(source.to_owned()))
        || !py_eq(
            document.get("project_id").unwrap_or(&Value::Null),
            issue.get("project_id").unwrap_or(&Value::Null),
        )
        || document.get("publication_verified") != Some(&Value::Bool(true))
        || document.get("reconciliation_only") != Some(&Value::Bool(true))
        || !matches!(document.get("approval_ref"), Some(Value::String(text)) if !python_strip(text).is_empty())
        || !pattern_matches(document.get("head").unwrap_or(&Value::Null), is_sha)
        || !pattern_matches(document.get("merge_commit").unwrap_or(&Value::Null), is_sha)
    {
        return odd("consumed_publication_receipt_mismatch");
    }
    // This opt-in is deliberately narrower than ordinary managed delivery.
    let scope_ok = metadata(issue, "delivery_review_only", Value::Null) == Value::Bool(true)
        && metadata(issue, "merge_authorized", Value::Null) == Value::Bool(false)
        && truthy(&metadata(issue, "sdk_wave_id", Value::Null))
        && matches!(
            metadata(issue, "sdk_stage", Value::Null),
            Value::String(stage) if stage == "baseline" || stage == "downstream"
        );
    if !scope_ok {
        return odd("consumed_publication_source_scope_mismatch");
    }
    if prs.len() != 1 || !all_merged(prs) {
        return odd("consumed_publication_not_exactly_one_merged_pr");
    }
    let pr = prs[0].as_object();
    let pr = match pr {
        Some(pr) => pr,
        None => return odd("consumed_publication_not_exactly_one_merged_pr"),
    };
    let receipt_head = document.get("head").unwrap_or(&Value::Null);
    let hold = metadata(issue, "delivery_publication_hold_head", Value::Null);
    let identity_ok = py_eq(
        pr.get("url").unwrap_or(&Value::Null),
        document.get("pr_url").unwrap_or(&Value::Null),
    ) && py_eq(pr.get("head").unwrap_or(&Value::Null), receipt_head)
        && py_eq(
            pr.get("merge_commit").unwrap_or(&Value::Null),
            document.get("merge_commit").unwrap_or(&Value::Null),
        )
        && truthy(document.get("repo_node_id").unwrap_or(&Value::Null))
        && py_eq(
            pr.get("repo_node_id").unwrap_or(&Value::Null),
            document.get("repo_node_id").unwrap_or(&Value::Null),
        )
        && (hold.is_null() || py_eq(&hold, receipt_head));
    if !identity_ok {
        return odd("consumed_publication_pr_identity_mismatch");
    }
    let approvals = metadata(issue, "delivery_review_heads", Value::Object(Map::new()));
    let approval_ok = approvals.as_object().is_some_and(|approvals| {
        let key = pr.get("head").and_then(Value::as_str);
        key.and_then(|key| approvals.get(key)) == Some(&Value::String("approved".to_owned()))
    });
    let reason_absent = pr.get("reason").is_none_or(Value::is_null);
    if !reason_absent || pr.get("independent_reviewed") != Some(&Value::Bool(true)) || !approval_ok
    {
        return odd("consumed_publication_quality_unverified");
    }
    ledger_reason(ledger, &Value::String(source.to_owned()), receipt_head)
}

/// Handle one stdio request.
///
/// `operation` selects the ported function and defaults to `guard_reason`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let fields = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let operation = match fields.get("operation") {
        None | Some(Value::Null) => "guard_reason",
        Some(Value::String(operation)) => operation.as_str(),
        Some(_) => return Err(OpsError::invalid_request("operation must be a string")),
    };
    match operation {
        "guard_reason" => {
            let issue = fields
                .get("issue")
                .filter(|issue| issue.is_object())
                .ok_or_else(|| OpsError::invalid_request("issue must be an object"))?;
            let prs = object_list(fields.get("prs"), "prs")?;
            let receipt = document_source(fields.get("receipt"), "receipt")?;
            let ledger = ledger_facts(fields.get("ledger"))?;
            Ok(reason_value(guard_reason(issue, &prs, &receipt, &ledger)))
        }
        "ledger_reason" => {
            let source = fields
                .get("source_id")
                .ok_or_else(|| OpsError::invalid_request("source_id is required"))?;
            let head = fields
                .get("head")
                .ok_or_else(|| OpsError::invalid_request("head is required"))?;
            let ledger = ledger_facts(fields.get("ledger"))?;
            Ok(reason_value(ledger_reason(&ledger, source, head)))
        }
        "digest" => {
            let value = fields
                .get("value")
                .ok_or_else(|| OpsError::invalid_request("value is required"))?;
            Ok(Value::String(digest(value)))
        }
        "all_merged" => {
            let prs = object_list(fields.get("prs"), "prs")?;
            Ok(Value::Bool(all_merged(&prs)))
        }
        other => Err(OpsError::invalid_request(format!(
            "unknown operation: {other}"
        ))),
    }
}

fn reason_value(reason: Option<String>) -> Value {
    reason.map_or(Value::Null, Value::String)
}

fn object_list(value: Option<&Value>, field: &str) -> Result<Vec<Value>, OpsError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) if items.iter().all(Value::is_object) => Ok(items.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{field} must be an array of objects"
        ))),
    }
}

fn document_source(value: Option<&Value>, field: &str) -> Result<DocumentSource, OpsError> {
    let Some(value) = value else {
        return Ok(DocumentSource::unavailable());
    };
    let fields = value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))?;
    let available = match fields.get("available") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(OpsError::invalid_request(format!(
                "{field}.available must be a boolean"
            )))
        }
    };
    Ok(DocumentSource {
        available,
        document: fields.get("document").cloned().unwrap_or(Value::Null),
    })
}

fn ledger_facts(value: Option<&Value>) -> Result<LedgerFacts, OpsError> {
    let Some(value) = value else {
        return Ok(LedgerFacts::unavailable());
    };
    let fields = value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("ledger must be an object"))?;
    let available = boolean_field(fields, "available", "ledger")?;
    let writable = boolean_field(fields, "writable", "ledger")?;
    let text = match fields.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err(OpsError::invalid_request("ledger.text must be a string")),
    };
    Ok(LedgerFacts {
        available,
        writable,
        text,
        host: string_field(fields, "host", "ledger")?,
        path: string_field(fields, "path", "ledger")?,
        authority: document_source(fields.get("authority"), "ledger.authority")?,
    })
}

fn boolean_field(fields: &Map<String, Value>, key: &str, owner: &str) -> Result<bool, OpsError> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{owner}.{key} must be a boolean"
        ))),
    }
}

fn string_field(fields: &Map<String, Value>, key: &str, owner: &str) -> Result<String, OpsError> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{owner}.{key} must be a string"
        ))),
    }
}
