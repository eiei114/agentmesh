//! Offline Autopilot failure classification and compact feedback-event shaping.
//!
//! This crate ports the deterministic half of `autopilot_common.py` that starts
//! at `summarize_stderr` and ends at `build_failure_feedback_event`. It reads
//! nothing: the caller supplies the run payload, the issue, the stderr text and
//! the session JSONL text. It does not call Multica, run git, or open a file.
//!
//! Python stays the authority. `testdata/` holds this port's parity fixtures,
//! generated from the vault module by `testdata/regenerate.py`.
//!
//! # Classification order is the contract
//!
//! [`classify_failure_code`] checks `issue_blocked`, `watchdog_idle`,
//! `runtime_offline`, `extension_load`, `provider_auth`, `provider_capacity`,
//! then the `init_only` branch (`extension_load` else `pi_boot`), else
//! `unknown_failure`. Swapping two checks silently renames failures, so the
//! order is pinned by parity cases and by the crate README.

use agentmesh_ops_autopilot_common::metadata;
use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// Record types that carry no progress on their own, from
/// `INIT_ONLY_RECORD_TYPES` in `autopilot_common.py`.
pub const INIT_ONLY_RECORD_TYPES: &[&str] = &[
    "session",
    "model_change",
    "thinking_level_change",
    "session_info",
    "custom",
];

/// `TITLE_BLOCK_HINTS` from `autopilot_common.py`, in order.
pub const TITLE_BLOCK_HINTS: &[&str] = &[
    "pending human input",
    "waiting on human",
    "needs decision",
    "pending approval",
    "requires human approval",
    "human confirmation",
    "unclear decision",
    "保留（人間確認）",
    "人間確認待ち",
    "承認待ち",
    "要判断",
];

/// `BODY_BLOCK_HINTS` from `autopilot_common.py`, in order.
pub const BODY_BLOCK_HINTS: &[&str] = &[
    "pending human input",
    "needs decision",
    "waiting on human",
    "human input required",
    "blocked pending",
    "requires human approval",
    "human confirmation required",
    "人間確認待ち",
    "承認待ち",
    "要判断",
];

/// One token of a hand-written matcher.
///
/// The workspace has no `regex` entry, so the port spells each Python pattern
/// out as a token sequence instead of pulling in a new third-party dependency.
/// Every token is matched case-insensitively: the search haystack is lowercased
/// once and every literal below is written lowercase.
#[derive(Clone, Copy)]
pub enum Token {
    /// A literal: `needle`.
    Lit(&'static str),
    /// An optional literal: `(?:needle)?`, also used for `s?` and `(?:the )?`.
    Opt(&'static str),
    /// `.` repeated, never crossing a newline: `.*`.
    AnyStar,
    /// `\s*`.
    SpaceStar,
    /// Exactly one space or underscore: `[_ ]`.
    SpaceOrUnderscore,
    /// A literal bounded by word boundaries on both sides: `\bneedle\b`.
    Word(&'static str),
    /// One of the alternatives, then the rest of the pattern: `a|b`.
    Alt(&'static [&'static str]),
}

/// One pattern: a token sequence that has to appear somewhere in the text.
pub type Pattern = &'static [Token];

/// `ISSUE_BLOCKED_PATTERNS` from `autopilot_common.py`, in order.
///
/// `\bblocked\b`, `pending human input`, `waiting on human`, `preflight_failed`,
/// `issue_blocked`.
pub const ISSUE_BLOCKED_PATTERNS: &[Pattern] = &[
    &[Token::Word("blocked")],
    &[Token::Lit("pending human input")],
    &[Token::Lit("waiting on human")],
    &[Token::Lit("preflight_failed")],
    &[Token::Lit("issue_blocked")],
];

/// `WATCHDOG_IDLE_PATTERNS` from `autopilot_common.py`, in order.
///
/// `idle watchdog`, `watchdog.*terminat`, `todo_assigned_but_idle`,
/// `assigned but idle`, `no progress`.
pub const WATCHDOG_IDLE_PATTERNS: &[Pattern] = &[
    &[Token::Lit("idle watchdog")],
    &[
        Token::Lit("watchdog"),
        Token::AnyStar,
        Token::Lit("terminat"),
    ],
    &[Token::Lit("todo_assigned_but_idle")],
    &[Token::Lit("assigned but idle")],
    &[Token::Lit("no progress")],
];

/// `RUNTIME_OFFLINE_PATTERNS` from `autopilot_common.py`, in order.
///
/// `runtime offline`, `daemon offline`, `no runtimes? online`,
/// `runtime unavailable`, `could not connect to (?:the )?daemon`,
/// `runtime not found`.
pub const RUNTIME_OFFLINE_PATTERNS: &[Pattern] = &[
    &[Token::Lit("runtime offline")],
    &[Token::Lit("daemon offline")],
    &[
        Token::Lit("no runtime"),
        Token::Opt("s"),
        Token::Lit(" online"),
    ],
    &[Token::Lit("runtime unavailable")],
    &[
        Token::Lit("could not connect to "),
        Token::Opt("the "),
        Token::Lit("daemon"),
    ],
    &[Token::Lit("runtime not found")],
];

/// `EXTENSION_LOAD_PATTERNS` from `autopilot_common.py`, in order.
///
/// `extension path does not exist`, `unknown option:\s*--agent-bundle`,
/// `failed to load extension`, `extension load`, `tool conflict`,
/// `agent-bundle-loader`, `duplicate.*extension`.
pub const EXTENSION_LOAD_PATTERNS: &[Pattern] = &[
    &[Token::Lit("extension path does not exist")],
    &[
        Token::Lit("unknown option:"),
        Token::SpaceStar,
        Token::Lit("--agent-bundle"),
    ],
    &[Token::Lit("failed to load extension")],
    &[Token::Lit("extension load")],
    &[Token::Lit("tool conflict")],
    &[Token::Lit("agent-bundle-loader")],
    &[
        Token::Lit("duplicate"),
        Token::AnyStar,
        Token::Lit("extension"),
    ],
];

/// `PROVIDER_AUTH_PATTERNS` from `autopilot_common.py`, in order.
///
/// `\b401\b`, `\b403\b`, `unauthorized`, `authentication failed`,
/// `invalid api key`, `oauth`, `credential`,
/// `auth(?:entication)? (?:error|failed|required)`.
pub const PROVIDER_AUTH_PATTERNS: &[Pattern] = &[
    &[Token::Word("401")],
    &[Token::Word("403")],
    &[Token::Lit("unauthorized")],
    &[Token::Lit("authentication failed")],
    &[Token::Lit("invalid api key")],
    &[Token::Lit("oauth")],
    &[Token::Lit("credential")],
    &[
        Token::Lit("auth"),
        Token::Opt("entication"),
        Token::Lit(" "),
        Token::Alt(&["error", "failed", "required"]),
    ],
];

/// `PROVIDER_CAPACITY_PATTERNS` from `autopilot_common.py`, in order.
///
/// `\b429\b`, `rate limit`, `quota`, `capacity`, `overloaded`,
/// `too many requests`, `resource_exhausted`, `insufficient_quota`,
/// `free[_ ]usage[_ ]limit|FreeUsageLimit`.
pub const PROVIDER_CAPACITY_PATTERNS: &[Pattern] = &[
    &[Token::Word("429")],
    &[Token::Lit("rate limit")],
    &[Token::Lit("quota")],
    &[Token::Lit("capacity")],
    &[Token::Lit("overloaded")],
    &[Token::Lit("too many requests")],
    &[Token::Lit("resource_exhausted")],
    &[Token::Lit("insufficient_quota")],
    &[
        Token::Lit("free"),
        Token::SpaceOrUnderscore,
        Token::Lit("usage"),
        Token::SpaceOrUnderscore,
        Token::Lit("limit"),
    ],
    &[Token::Lit("freeusagelimit")],
];

/// One `EXIT_CODE_PATTERNS` shape: a case-insensitive prefix, a greedy `\d+`
/// capture, and an optional literal that has to follow the digits.
#[derive(Clone, Copy, Debug)]
pub struct ExitCodeShape {
    /// Text before the captured digits.
    pub prefix: &'static str,
    /// Text that has to follow the captured digits.
    pub suffix: Option<&'static str>,
}

/// `EXIT_CODE_PATTERNS` from `autopilot_common.py`, in order.
///
/// `exit status (\d+)`, `exit code (\d+)`, `terminated \(exit (\d+)\)`,
/// `exited with code (\d+)`.
pub const EXIT_CODE_PATTERNS: &[ExitCodeShape] = &[
    ExitCodeShape {
        prefix: "exit status ",
        suffix: None,
    },
    ExitCodeShape {
        prefix: "exit code ",
        suffix: None,
    },
    ExitCodeShape {
        prefix: "terminated (exit ",
        suffix: Some(")"),
    },
    ExitCodeShape {
        prefix: "exited with code ",
        suffix: None,
    },
];

/// Python's `str.isspace()`, which also accepts the ASCII information
/// separators that Unicode `White_Space` leaves out.
pub(crate) fn py_is_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

/// Python's `str.splitlines()` boundaries, without the terminators.
pub(crate) fn py_splitlines(text: &str) -> Vec<&str> {
    const BOUNDARIES: [char; 10] = [
        '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
        '\u{2029}',
    ];
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if !BOUNDARIES.contains(&ch) {
            continue;
        }
        lines.push(&text[start..index]);
        start = index + ch.len_utf8();
        if ch == '\r' {
            if let Some(&(next_index, '\n')) = chars.peek() {
                chars.next();
                start = next_index + 1;
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Python truthiness for a JSON value.
pub(crate) fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|float| float != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// Python's `float.__str__`: shortest round-trip text, always with a decimal
/// point or an exponent.
fn py_float_str(value: f64) -> String {
    let text = format!("{value}");
    if text.contains(['.', 'e', 'E']) || !value.is_finite() {
        text
    } else {
        format!("{text}.0")
    }
}

/// Python's `str()` for a JSON number.
pub(crate) fn py_number_str(number: &serde_json::Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    if let Some(integer) = number.as_u64() {
        return integer.to_string();
    }
    number.as_f64().map_or_else(
        || number.to_string(),
        |float| {
            if float.is_nan() {
                "nan".to_owned()
            } else if float.is_infinite() {
                if float > 0.0 { "inf" } else { "-inf" }.to_owned()
            } else {
                py_float_str(float)
            }
        },
    )
}

/// Python's `str(value)` for the scalar types this port reads as text.
///
/// Python would render a list or a dict with its `repr`. The port rejects those
/// instead of approximating the repr, so a comparison against Python either
/// matches exactly or fails loudly. See the crate README, `## Boundaries`.
fn py_str(value: &Value, field: &str) -> Result<String, OpsError> {
    match value {
        Value::Null => Ok("None".to_owned()),
        Value::Bool(flag) => Ok(if *flag { "True" } else { "False" }.to_owned()),
        Value::Number(number) => Ok(py_number_str(number)),
        Value::String(text) => Ok(text.clone()),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(format!(
            "{field} is a JSON list or object; this port only reads scalar text"
        ))),
    }
}

/// Python's `str(value or "")`.
fn text_or_empty(value: Option<&Value>, field: &str) -> Result<String, OpsError> {
    match value {
        Some(value) if py_truthy(Some(value)) => py_str(value, field),
        _ => Ok(String::new()),
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn find_from(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    haystack.get(from..)?.find(needle).map(|index| from + index)
}

/// Every index this walk hands back is a char boundary: `haystack.get(at..)`
/// rejects a byte position inside a multi-byte character, and the `.*` / `\s*`
/// scans only enumerate boundaries. Python's matcher works on characters, so a
/// non-boundary position is never a match position either.
fn match_from(tokens: &[Token], haystack: &str, at: usize) -> bool {
    let Some((token, rest)) = tokens.split_first() else {
        return true;
    };
    let Some(remaining) = haystack.get(at..) else {
        return false;
    };
    match *token {
        Token::Lit(literal) => {
            remaining.starts_with(literal) && match_from(rest, haystack, at + literal.len())
        }
        Token::Opt(literal) => {
            (remaining.starts_with(literal) && match_from(rest, haystack, at + literal.len()))
                || match_from(rest, haystack, at)
        }
        Token::Alt(alternatives) => alternatives.iter().any(|alternative| {
            remaining.starts_with(alternative) && match_from(rest, haystack, at + alternative.len())
        }),
        Token::SpaceOrUnderscore => {
            remaining.starts_with([' ', '_']) && match_from(rest, haystack, at + 1)
        }
        Token::SpaceStar => {
            let mut end = at;
            for ch in remaining.chars() {
                if !py_is_space(ch) {
                    break;
                }
                end += ch.len_utf8();
            }
            (at..=end)
                .rev()
                .filter(|index| haystack.is_char_boundary(*index))
                .any(|index| match_from(rest, haystack, index))
        }
        Token::AnyStar => {
            let limit = remaining
                .find('\n')
                .map_or(haystack.len(), |index| at + index);
            (at..=limit)
                .rev()
                .filter(|index| haystack.is_char_boundary(*index))
                .any(|index| match_from(rest, haystack, index))
        }
        Token::Word(word) => {
            let mut search = at;
            while let Some(found) = find_from(haystack, word, search) {
                let before_ok = haystack[..found]
                    .chars()
                    .next_back()
                    .is_none_or(|ch| !is_word_char(ch));
                let after = found + word.len();
                let after_ok = haystack[after..]
                    .chars()
                    .next()
                    .is_none_or(|ch| !is_word_char(ch));
                if before_ok && after_ok && match_from(rest, haystack, after) {
                    return true;
                }
                search = after;
            }
            false
        }
    }
}

fn search_pattern(pattern: Pattern, haystack: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    (0..=haystack.len())
        .filter(|index| haystack.is_char_boundary(*index))
        .any(|index| match_from(pattern, haystack, index))
}

fn matches_any(haystack: &str, patterns: &[Pattern]) -> bool {
    patterns
        .iter()
        .any(|pattern| search_pattern(pattern, haystack))
}

fn search_exit_code(haystack: &str, shape: &ExitCodeShape) -> Option<i64> {
    let mut from = 0;
    while let Some(found) = find_from(haystack, shape.prefix, from) {
        let digits_at = found + shape.prefix.len();
        let digits: String = haystack[digits_at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() {
            let after = digits_at + digits.len();
            let suffix_ok = shape
                .suffix
                .is_none_or(|suffix| haystack[after..].starts_with(suffix));
            if suffix_ok {
                if let Ok(code) = digits.parse::<i64>() {
                    return Some(code);
                }
            }
        }
        from = digits_at;
    }
    None
}

/// Python's `int(value)` for the types a JSON document can carry; `None` when
/// Python's cast would raise.
fn cast_explicit(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                return Some(integer);
            }
            let float = number.as_f64()?;
            if float.is_finite() && float.abs() < 9.2e18 {
                Some(float as i64)
            } else {
                None
            }
        }
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// `summarize_stderr`: collapse every non-blank line to one line joined with a
/// single space, then truncate to `limit - 1` characters plus `…`.
#[must_use]
pub fn summarize_stderr(text: &str, limit: isize) -> String {
    let normalized = text.replace("\r\n", "\n");
    let cleaned = py_splitlines(&normalized)
        .into_iter()
        .map(|line| line.trim_matches(py_is_space))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return String::new();
    }
    let length = cleaned.chars().count() as isize;
    if length <= limit {
        return cleaned;
    }
    let end = if limit >= 1 {
        limit - 1
    } else {
        (length + limit - 1).max(0)
    };
    let mut summary: String = cleaned.chars().take(end as usize).collect();
    summary.push('…');
    summary
}

/// `extract_exit_code`: an explicit value wins when Python can cast it,
/// otherwise the first `EXIT_CODE_PATTERNS` match in the first non-empty text.
#[must_use]
pub fn extract_exit_code(texts: &[&str], explicit: Option<&Value>) -> Option<i64> {
    if let Some(explicit) = explicit {
        if !explicit.is_null() {
            if let Some(code) = cast_explicit(explicit) {
                return Some(code);
            }
        }
    }
    for text in texts {
        if text.is_empty() {
            continue;
        }
        let haystack = text.to_lowercase();
        for shape in EXIT_CODE_PATTERNS {
            if let Some(code) = search_exit_code(&haystack, shape) {
                return Some(code);
            }
        }
    }
    None
}

/// `_message_has_progress`: whether one session message carries progress.
pub fn message_has_progress(message: &Map<String, Value>) -> Result<bool, OpsError> {
    let role = text_or_empty(message.get("role"), "message.role")?;
    let content = message.get("content");
    let content_text = match content {
        Some(Value::String(text)) => !text.trim_matches(py_is_space).is_empty(),
        _ => false,
    };
    let content_list = matches!(content, Some(Value::Array(items)) if !items.is_empty());
    match role.as_str() {
        "user" => Ok(content_text || content_list),
        "assistant" => Ok(py_truthy(message.get("usage"))
            || py_truthy(message.get("toolCalls"))
            || py_truthy(message.get("tool_calls"))
            || content_text
            || content_list),
        "toolResult" => Ok(true),
        _ => Ok(false),
    }
}

/// The `analyze_session_progress` record, with every Python key in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionProgress {
    /// `session_file`
    pub session_file: Option<String>,
    /// `line_count`
    pub line_count: u64,
    /// `record_types`
    pub record_types: Vec<String>,
    /// `has_user_progress`
    pub has_user_progress: bool,
    /// `has_assistant_progress`
    pub has_assistant_progress: bool,
    /// `init_only`
    pub init_only: bool,
    /// `model_provider`
    pub model_provider: Option<String>,
    /// `model_name`
    pub model_name: Option<String>,
    /// `malformed_line_count`
    pub malformed_line_count: u64,
    /// `warning`
    pub warning: Option<String>,
}

impl SessionProgress {
    fn empty(session_path: Option<&str>) -> Self {
        Self {
            session_file: session_path.map(str::to_owned),
            line_count: 0,
            record_types: Vec::new(),
            has_user_progress: false,
            has_assistant_progress: false,
            init_only: false,
            model_provider: None,
            model_name: None,
            malformed_line_count: 0,
            warning: None,
        }
    }

    /// The whole record as Python returns it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "session_file": self.session_file,
            "line_count": self.line_count,
            "record_types": self.record_types,
            "has_user_progress": self.has_user_progress,
            "has_assistant_progress": self.has_assistant_progress,
            "init_only": self.init_only,
            "model_provider": self.model_provider,
            "model_name": self.model_name,
            "malformed_line_count": self.malformed_line_count,
            "warning": self.warning,
        })
    }

    /// The compact subset `observe_autopilot_failure` keeps on the observation.
    #[must_use]
    pub fn evidence(&self) -> Value {
        json!({
            "line_count": self.line_count,
            "record_types": self.record_types,
            "has_user_progress": self.has_user_progress,
            "has_assistant_progress": self.has_assistant_progress,
            "init_only": self.init_only,
            "malformed_line_count": self.malformed_line_count,
            "warning": self.warning,
        })
    }
}

/// `analyze_session_progress` over text the caller already loaded.
///
/// Python opens `session_path`. The port takes the decoded file text as
/// `session_text` instead: `None` stands for a missing file, so no file access
/// happens here. A blank path and a missing text reproduce Python's
/// `session_path_missing` and `session_file_missing` warnings.
pub fn analyze_session_progress(
    session_path: Option<&str>,
    session_text: Option<&str>,
) -> Result<SessionProgress, OpsError> {
    let mut progress = SessionProgress::empty(session_path);
    let Some(path) = session_path.filter(|path| !path.is_empty()) else {
        progress.warning = Some("session_path_missing".to_owned());
        return Ok(progress);
    };
    let Some(text) = session_text else {
        progress.warning = Some("session_file_missing".to_owned());
        return Ok(progress);
    };
    progress.session_file = Some(path.to_owned());
    let mut types_seen = Vec::new();
    for line in py_splitlines(text) {
        if line.trim_matches(py_is_space).is_empty() {
            continue;
        }
        progress.line_count += 1;
        let Ok(item) = serde_json::from_str::<Value>(line) else {
            progress.malformed_line_count += 1;
            continue;
        };
        let Value::Object(item) = item else {
            progress.malformed_line_count += 1;
            continue;
        };
        let item_type = text_or_empty(item.get("type"), "session record type")?;
        if !item_type.is_empty() && !types_seen.contains(&item_type) {
            types_seen.push(item_type.clone());
        }
        if item_type == "model_change" {
            if py_truthy(item.get("provider")) {
                progress.model_provider =
                    Some(text_or_empty(item.get("provider"), "session provider")?);
            }
            if py_truthy(item.get("modelId")) {
                progress.model_name = Some(text_or_empty(item.get("modelId"), "session modelId")?);
            }
        }
        let Some(Value::Object(message)) = item.get("message") else {
            continue;
        };
        if py_truthy(message.get("provider")) && progress.model_provider.is_none() {
            progress.model_provider =
                Some(text_or_empty(message.get("provider"), "message provider")?);
        }
        if py_truthy(message.get("model")) && progress.model_name.is_none() {
            progress.model_name = Some(text_or_empty(message.get("model"), "message model")?);
        }
        let role = text_or_empty(message.get("role"), "message role")?;
        let has_progress = message_has_progress(message)?;
        if role == "user" && has_progress {
            progress.has_user_progress = true;
        }
        if (role == "assistant" || role == "toolResult") && has_progress {
            progress.has_assistant_progress = true;
        }
    }
    types_seen.sort();
    progress.init_only = !types_seen.is_empty()
        && types_seen
            .iter()
            .all(|record| INIT_ONLY_RECORD_TYPES.contains(&record.as_str()))
        && !progress.has_user_progress
        && !progress.has_assistant_progress;
    progress.record_types = types_seen;
    Ok(progress)
}

fn issue_body_text(issue: &Map<String, Value>) -> Result<String, OpsError> {
    let mut text = text_or_empty(issue.get("description"), "issue.description")?;
    if text.starts_with("---\n") {
        if let Some((_, rest)) = text.split_once("\n---\n") {
            text = rest.to_owned();
        }
    }
    Ok(text.to_lowercase())
}

/// `blocked_text_reason`: a block hint in the lowercased title or body.
pub fn blocked_text_reason(issue: &Map<String, Value>) -> Result<bool, OpsError> {
    let title = text_or_empty(issue.get("title"), "issue.title")?.to_lowercase();
    let body = issue_body_text(issue)?;
    Ok(TITLE_BLOCK_HINTS.iter().any(|hint| title.contains(hint))
        || BODY_BLOCK_HINTS.iter().any(|hint| body.contains(hint)))
}

/// `issue_blocked_evidence`: a blocked status, `blocked_reason`/`waiting_on`
/// metadata, a block hint in the issue text, then `ISSUE_BLOCKED_PATTERNS` over
/// the evidence text.
pub fn issue_blocked_evidence(
    issue: Option<&Map<String, Value>>,
    evidence_text: &str,
) -> Result<bool, OpsError> {
    let issue = issue.filter(|map| !map.is_empty());
    if issue.is_none() && evidence_text.is_empty() {
        return Ok(false);
    }
    if let Some(issue) = issue {
        let status = text_or_empty(issue.get("status"), "issue.status")?.to_lowercase();
        if status == "blocked" {
            return Ok(true);
        }
        if py_truthy(Some(&metadata(issue, "blocked_reason", Value::Null)))
            || py_truthy(Some(&metadata(issue, "waiting_on", Value::Null)))
        {
            return Ok(true);
        }
        if blocked_text_reason(issue)? {
            return Ok(true);
        }
    }
    Ok(matches_any(
        &evidence_text.to_lowercase(),
        ISSUE_BLOCKED_PATTERNS,
    ))
}

/// `classify_failure_code`: the classification order is the contract.
pub fn classify_failure_code(
    evidence_text: &str,
    issue: Option<&Map<String, Value>>,
    session_progress: Option<&Value>,
) -> Result<&'static str, OpsError> {
    let haystack = evidence_text.to_lowercase();
    if issue_blocked_evidence(issue, evidence_text)? {
        return Ok("issue_blocked");
    }
    for (patterns, code) in [
        (WATCHDOG_IDLE_PATTERNS, "watchdog_idle"),
        (RUNTIME_OFFLINE_PATTERNS, "runtime_offline"),
        (EXTENSION_LOAD_PATTERNS, "extension_load"),
        (PROVIDER_AUTH_PATTERNS, "provider_auth"),
        (PROVIDER_CAPACITY_PATTERNS, "provider_capacity"),
    ] {
        if matches_any(&haystack, patterns) {
            return Ok(code);
        }
    }
    if py_truthy(session_progress.and_then(|progress| progress.get("init_only"))) {
        if matches_any(&haystack, EXTENSION_LOAD_PATTERNS) {
            return Ok("extension_load");
        }
        return Ok("pi_boot");
    }
    Ok("unknown_failure")
}

/// `run_failure_evidence`: `(combined, error, stderr-or-output)` from a run.
pub fn run_failure_evidence(
    run: Option<&Map<String, Value>>,
) -> Result<(String, String, String), OpsError> {
    let run = run.cloned().unwrap_or_default();
    let error = text_or_empty(run.get("error"), "run.error")?
        .trim()
        .to_owned();
    let result = run.get("result").and_then(Value::as_object);
    let output = text_or_empty(
        result.and_then(|map| map.get("output")),
        "run.result.output",
    )?
    .trim()
    .to_owned();
    let stderr = text_or_empty(
        result.and_then(|map| map.get("stderr")),
        "run.result.stderr",
    )?
    .trim()
    .to_owned();
    let combined = [&error, &stderr, &output]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    let stderr_or_output = if stderr.is_empty() { output } else { stderr };
    Ok((combined, error, stderr_or_output))
}

/// `run_session_path`: the run result's `session_id` when it is truthy.
pub fn run_session_path(run: Option<&Map<String, Value>>) -> Result<Option<String>, OpsError> {
    let Some(session_id) = run
        .and_then(|run| run.get("result"))
        .and_then(Value::as_object)
        .and_then(|result| result.get("session_id"))
    else {
        return Ok(None);
    };
    if py_truthy(Some(session_id)) {
        Ok(Some(py_str(session_id, "run.result.session_id")?))
    } else {
        Ok(None)
    }
}

/// `FailureObservation`, with Python's field order.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct FailureObservation {
    /// `failure_code`
    pub failure_code: String,
    /// `exit_code`
    #[serde(default)]
    pub exit_code: Option<i64>,
    /// `stderr_summary`
    #[serde(default)]
    pub stderr_summary: String,
    /// `model_provider`
    #[serde(default)]
    pub model_provider: Option<String>,
    /// `model_name`
    #[serde(default)]
    pub model_name: Option<String>,
    /// `runtime_id`
    #[serde(default)]
    pub runtime_id: Option<String>,
    /// `run_id`
    #[serde(default)]
    pub run_id: Option<String>,
    /// `task_id`
    #[serde(default)]
    pub task_id: Option<String>,
    /// `agent_id`
    #[serde(default)]
    pub agent_id: Option<String>,
    /// `session_path`
    #[serde(default)]
    pub session_path: Option<String>,
    /// `session_progress`
    #[serde(default = "empty_object")]
    pub session_progress: Value,
    /// `run_status`
    #[serde(default)]
    pub run_status: Option<String>,
    /// `watchdog_detail`
    #[serde(default = "empty_object")]
    pub watchdog_detail: Value,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

impl FailureObservation {
    /// Python's `dataclasses.asdict` for this record.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "failure_code": self.failure_code,
            "exit_code": self.exit_code,
            "stderr_summary": self.stderr_summary,
            "model_provider": self.model_provider,
            "model_name": self.model_name,
            "runtime_id": self.runtime_id,
            "run_id": self.run_id,
            "task_id": self.task_id,
            "agent_id": self.agent_id,
            "session_path": self.session_path,
            "session_progress": self.session_progress,
            "run_status": self.run_status,
            "watchdog_detail": self.watchdog_detail,
        })
    }
}

/// Everything `observe_autopilot_failure` reads.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ObserveRequest {
    /// `run`
    #[serde(default)]
    pub run: Option<Map<String, Value>>,
    /// `issue`
    #[serde(default)]
    pub issue: Option<Map<String, Value>>,
    /// `stderr`; absent or null means "not supplied", as Python's `None` does.
    #[serde(default)]
    pub stderr: Option<String>,
    /// `exit_code`
    #[serde(default)]
    pub exit_code: Option<Value>,
    /// `session_path`
    #[serde(default)]
    pub session_path: Option<String>,
    /// Decoded session JSONL text; `None` stands for a missing file.
    #[serde(default)]
    pub session_text: Option<String>,
    /// `run_messages`
    #[serde(default)]
    pub run_messages: Vec<Value>,
    /// `heartbeats`, as the prefixed lines the caller collected.
    #[serde(default)]
    pub heartbeat_lines: Option<HeartbeatLines>,
    /// Pinned clock, RFC 3339. Required only when the evidence shows a
    /// watchdog-idle run, because Python reads the system clock there.
    #[serde(default)]
    pub now: Option<String>,
}

/// Heartbeat lines as either one multiline string or an array of lines.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum HeartbeatLines {
    /// One multiline string.
    One(String),
    /// An array of lines.
    Many(Vec<String>),
}

impl HeartbeatLines {
    fn joined(&self) -> String {
        match self {
            Self::One(text) => text.clone(),
            Self::Many(lines) => lines.join("\n"),
        }
    }
}

/// `str(value)` for a scalar the note formats. The heartbeat detail only
/// carries strings, numbers and null; a container falls back to its JSON text.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_owned(),
        Value::Number(number) => py_number_str(number),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

/// `summarize_watchdog_failure_note` from `autopilot_heartbeat.py`.
#[must_use]
pub fn summarize_watchdog_failure_note(detail: &Value) -> String {
    let field = |key: &str| -> String {
        match detail.get(key) {
            Some(value) if py_truthy(Some(value)) => scalar_text(value),
            _ => "unknown".to_owned(),
        }
    };
    let elapsed = detail
        .get("elapsed_seconds")
        .map_or_else(|| "None".to_owned(), scalar_text);
    format!(
        "watchdog_idle phase={} event={} elapsed={elapsed}s session={}",
        field("last_phase"),
        field("last_event"),
        field("session_path"),
    )
}

/// `observe_autopilot_failure`: the deterministic failure observation.
pub fn observe_autopilot_failure(request: &ObserveRequest) -> Result<FailureObservation, OpsError> {
    let (combined, _error, _stderr) = run_failure_evidence(request.run.as_ref())?;
    let stderr = request.stderr.as_deref();
    let evidence_text = [combined.as_str(), stderr.unwrap_or_default()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let summary_text = stderr.unwrap_or(evidence_text.as_str());
    let stderr_summary = summarize_stderr(summary_text, 240);
    let resolved_session_path = match request.session_path.clone() {
        Some(path) if !path.is_empty() => Some(path),
        _ => run_session_path(request.run.as_ref())?,
    };
    let session_progress = analyze_session_progress(
        resolved_session_path.as_deref(),
        request.session_text.as_deref(),
    )?;
    let session_progress_value = session_progress.to_value();
    let haystack = evidence_text.to_lowercase();
    let failure_code = classify_failure_code(
        &evidence_text,
        request.issue.as_ref(),
        Some(&session_progress_value),
    )?;
    let heartbeats = match request.heartbeat_lines.as_ref() {
        Some(lines) if !lines.joined().trim().is_empty() => {
            agentmesh_autopilot_heartbeat::parse_heartbeat_lines(Some(&lines.joined()))
        }
        _ => agentmesh_autopilot_heartbeat::parse_heartbeat_lines(Some(&evidence_text)),
    };
    let resolved_exit_code = extract_exit_code(
        &[evidence_text.as_str(), stderr.unwrap_or_default()],
        request.exit_code.as_ref(),
    );
    let watchdog_detail = if failure_code == "watchdog_idle"
        || matches_any(&haystack, WATCHDOG_IDLE_PATTERNS)
    {
        let now_text = request.now.as_deref().ok_or_else(|| {
            OpsError::invalid_request(
                "observe_autopilot_failure needs `now` when the evidence shows watchdog-idle activity",
            )
        })?;
        let now = agentmesh_autopilot_heartbeat::parse_dt(Some(now_text)).ok_or_else(|| {
            OpsError::invalid_request(
                "observe_autopilot_failure `now` is not an RFC 3339 timestamp",
            )
        })?;
        let threshold = agentmesh_autopilot_heartbeat::DEFAULT_WATCHDOG_IDLE_THRESHOLD_SECONDS;
        agentmesh_autopilot_heartbeat::build_watchdog_failure_detail(
            &heartbeats,
            &request.run_messages,
            resolved_session_path.as_deref(),
            Some(&session_progress_value),
            now,
            threshold,
        )
    } else {
        empty_object()
    };
    let run = request.run.clone().unwrap_or_default();
    let run_field = |key: &str, field: &str| -> Result<Option<String>, OpsError> {
        match run.get(key) {
            Some(value) if py_truthy(Some(value)) => Ok(Some(py_str(value, field)?)),
            _ => Ok(None),
        }
    };
    let run_id = run_field("id", "run.id")?;
    Ok(FailureObservation {
        failure_code: failure_code.to_owned(),
        exit_code: resolved_exit_code,
        stderr_summary,
        model_provider: session_progress.model_provider.clone(),
        model_name: session_progress.model_name.clone(),
        runtime_id: run_field("runtime_id", "run.runtime_id")?,
        run_id: run_id.clone(),
        task_id: run_id,
        agent_id: run_field("agent_id", "run.agent_id")?,
        session_path: resolved_session_path,
        session_progress: session_progress.evidence(),
        run_status: run_field("status", "run.status")?,
        watchdog_detail,
    })
}

/// Everything `build_failure_feedback_event` reads besides the observation.
#[derive(Debug, Clone, Deserialize)]
pub struct FeedbackEventRequest {
    /// The observation being shaped.
    pub observation: FailureObservation,
    /// `controller`
    pub controller: String,
    /// `project_key`
    #[serde(default = "default_project_key")]
    pub project_key: String,
    /// `run_source`
    #[serde(default = "default_run_source")]
    pub run_source: String,
    /// `issue_key`
    #[serde(default)]
    pub issue_key: Option<String>,
    /// `ts`: Python defaults to `now_jst().isoformat()`; the port requires the
    /// caller's timestamp so a comparison stays deterministic.
    pub ts: String,
}

fn default_project_key() -> String {
    "workspace".to_owned()
}

fn default_run_source() -> String {
    "autopilot".to_owned()
}

fn option_int_str(value: Option<i64>) -> String {
    value.map_or_else(|| "None".to_owned(), |number| number.to_string())
}

/// `build_failure_feedback_event`: map an observation onto the feedback-events
/// schema.
///
/// # Errors
///
/// Returns [`OpsError::invalid_request`] when `ts` is empty. Python's `ts or
/// now_jst().isoformat()` would read the system clock there; the port takes the
/// caller's timestamp instead of inventing one.
pub fn build_failure_feedback_event(request: &FeedbackEventRequest) -> Result<Value, OpsError> {
    if request.ts.is_empty() {
        return Err(OpsError::invalid_request(
            "build_failure_feedback_event needs a `ts`; the port never reads the clock",
        ));
    }
    let observation = &request.observation;
    let controller = request.controller.as_str();
    let stderr = if observation.stderr_summary.is_empty() {
        "empty".to_owned()
    } else {
        observation.stderr_summary.clone()
    };
    let exit_code = option_int_str(observation.exit_code);
    let mut note = format!(
        "{controller} failed run failure_code={}; exit_code={exit_code}; stderr={stderr}",
        observation.failure_code
    );
    if py_truthy(Some(&observation.watchdog_detail)) {
        note = format!(
            "{controller} failed run failure_code={}; {}; exit_code={exit_code}; stderr={stderr}",
            observation.failure_code,
            summarize_watchdog_failure_note(&observation.watchdog_detail)
        );
    }
    let mut event = Map::new();
    event.insert("ts".to_owned(), json!(request.ts));
    event.insert("feedback_version".to_owned(), json!(1));
    event.insert("event_type".to_owned(), json!("run_finished"));
    event.insert("project_key".to_owned(), json!(request.project_key));
    event.insert("controller".to_owned(), json!(controller));
    event.insert("run_source".to_owned(), json!(request.run_source));
    event.insert("result_type".to_owned(), json!("failed_run"));
    event.insert(
        "feedback_code".to_owned(),
        json!(format!(
            "{}_failed_{}",
            controller.replace('-', "_"),
            observation.failure_code
        )),
    );
    event.insert("feedback_note".to_owned(), json!(note));
    event.insert("failure_code".to_owned(), json!(observation.failure_code));
    event.insert("exit_code".to_owned(), json!(observation.exit_code));
    event.insert(
        "stderr_summary".to_owned(),
        json!(observation.stderr_summary),
    );
    event.insert("task_kind".to_owned(), json!("failure_observation"));
    if let Some(issue_key) = request.issue_key.as_deref() {
        event.insert("issue_key".to_owned(), json!(issue_key));
    }
    if let Some(run_id) = observation.run_id.as_deref().filter(|id| !id.is_empty()) {
        event.insert("run_id".to_owned(), json!(run_id));
        event.insert("task_id".to_owned(), json!(observation.task_id));
    }
    if let Some(runtime_id) = observation
        .runtime_id
        .as_deref()
        .filter(|id| !id.is_empty())
    {
        event.insert("runtime_id".to_owned(), json!(runtime_id));
    }
    if let Some(agent_id) = observation.agent_id.as_deref().filter(|id| !id.is_empty()) {
        event.insert("agent_id".to_owned(), json!(agent_id));
    }
    if let Some(provider) = observation
        .model_provider
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        event.insert("model_provider".to_owned(), json!(provider));
    }
    if let Some(model) = observation
        .model_name
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        event.insert("model_name".to_owned(), json!(model));
    }
    if let Some(path) = observation
        .session_path
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        event.insert("session_file".to_owned(), json!(path));
    }
    if let Some(status) = observation
        .run_status
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        event.insert("run_status".to_owned(), json!(status));
    }
    if py_truthy(Some(&observation.session_progress)) {
        event.insert(
            "session_progress".to_owned(),
            observation.session_progress.clone(),
        );
    }
    if py_truthy(Some(&observation.watchdog_detail)) {
        event.insert(
            "watchdog_detail".to_owned(),
            observation.watchdog_detail.clone(),
        );
    }
    Ok(Value::Object(event))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    SummarizeStderr {
        text: String,
        #[serde(default)]
        limit: Option<isize>,
    },
    ExtractExitCode {
        texts: Vec<String>,
        #[serde(default)]
        explicit: Value,
    },
    MessageHasProgress {
        message: Map<String, Value>,
    },
    AnalyzeSessionProgress {
        #[serde(default)]
        session_path: Option<String>,
        #[serde(default)]
        session_text: Option<String>,
    },
    IssueBlockedEvidence {
        #[serde(default)]
        issue: Option<Map<String, Value>>,
        #[serde(default)]
        evidence_text: String,
    },
    ClassifyFailureCode {
        #[serde(default)]
        evidence_text: String,
        #[serde(default)]
        issue: Option<Map<String, Value>>,
        #[serde(default)]
        session_progress: Option<Value>,
    },
    RunFailureEvidence {
        #[serde(default)]
        run: Option<Map<String, Value>>,
    },
    ObserveAutopilotFailure {
        #[serde(flatten)]
        request: ObserveRequest,
    },
    BuildFailureFeedbackEvent {
        #[serde(flatten)]
        request: FeedbackEventRequest,
    },
    #[serde(rename = "summarize_watchdog_failure_note")]
    WatchdogFailureNote {
        detail: Value,
    },
}

/// Dispatch one stdio JSON request.
///
/// # Errors
///
/// Returns [`OpsError::invalid_request`] when the request does not match the
/// operation's input shape, including the scalar-text boundaries the crate
/// documents.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request: Request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid failure-classification operation"))?;
    match request {
        Request::SummarizeStderr { text, limit } => {
            Ok(json!(summarize_stderr(&text, limit.unwrap_or(240))))
        }
        Request::ExtractExitCode { texts, explicit } => {
            let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
            Ok(json!(extract_exit_code(&texts, Some(&explicit))))
        }
        Request::MessageHasProgress { message } => Ok(json!(message_has_progress(&message)?)),
        Request::AnalyzeSessionProgress {
            session_path,
            session_text,
        } => Ok(
            analyze_session_progress(session_path.as_deref(), session_text.as_deref())?.to_value(),
        ),
        Request::IssueBlockedEvidence {
            issue,
            evidence_text,
        } => Ok(json!(issue_blocked_evidence(
            issue.as_ref(),
            &evidence_text
        )?)),
        Request::ClassifyFailureCode {
            evidence_text,
            issue,
            session_progress,
        } => Ok(json!(classify_failure_code(
            &evidence_text,
            issue.as_ref(),
            session_progress.as_ref()
        )?)),
        Request::RunFailureEvidence { run } => {
            let (combined, error, stderr_or_output) = run_failure_evidence(run.as_ref())?;
            Ok(json!([combined, error, stderr_or_output]))
        }
        Request::ObserveAutopilotFailure { request } => {
            Ok(observe_autopilot_failure(&request)?.to_value())
        }
        Request::BuildFailureFeedbackEvent { request } => {
            Ok(build_failure_feedback_event(&request)?)
        }
        Request::WatchdogFailureNote { detail } => {
            Ok(json!(summarize_watchdog_failure_note(&detail)))
        }
    }
}
