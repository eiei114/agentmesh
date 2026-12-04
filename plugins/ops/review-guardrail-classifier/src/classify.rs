//! `normalize_finding_text`, `classify_guardrail` and the path hints.
//!
//! Term matching is a plain substring test against the normalized, lowercased
//! text, so no pattern engine is involved. Only the path hints use the shape of
//! a regex, and each of those is a literal on a lowercased haystack.

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};

use crate::rules::{GUARDRAIL_RULES, IMMEDIATE_RISK_TERMS};
use crate::text::{collapse_space_str, strip_coderabbit_header, strip_space};

/// Key returned when neither the text nor a path hint decides.
pub const UNCLASSIFIED: &str = "unclassified";

/// One entry of `PATH_HINT_RULES`.
enum PathHint {
    /// `\.github/workflows/` — the literal appears anywhere.
    Literal(&'static str, &'static str),
    /// `(?:^|/)tests/` — a whole path segment.
    Segment(&'static str, &'static str),
    /// `(?:^|/)package\.json$` — a basename at the end.
    Basename(&'static str, &'static str),
    /// `\.test\.(?:mjs|js|ts|cjs)$` — one of the test suffixes.
    TestFile(&'static str),
    /// `(?:^|/)extensions/index\.(?:ts|js|mjs)$`.
    ExtensionsIndex(&'static str),
}

/// `PATH_HINT_RULES` in table order; the first hint that matches decides.
const PATH_HINTS: &[PathHint] = &[
    PathHint::Literal(".github/workflows/", "G8-ci-workflow-permissions"),
    PathHint::Segment("tests/", "G10-behavioral-test-contract"),
    PathHint::TestFile("G10-behavioral-test-contract"),
    PathHint::Basename("package.json", "G1-release-state-consistency"),
    PathHint::Basename("package-lock.json", "G1-release-state-consistency"),
    PathHint::Basename("readme.md", "G2-package-docs-consistency"),
    PathHint::Basename("roadmap.md", "G2-package-docs-consistency"),
    PathHint::Basename("changelog.md", "G1-release-state-consistency"),
    PathHint::ExtensionsIndex("G11-docs-implementation-contract"),
];

const TEST_SUFFIXES: &[&str] = &[".test.mjs", ".test.js", ".test.ts", ".test.cjs"];
const EXTENSIONS_INDEX_SUFFIXES: &[&str] = &[
    "extensions/index.ts",
    "extensions/index.js",
    "extensions/index.mjs",
];

/// `true` when `tail` ends `path` and the remainder is empty or ends in `/`,
/// which is Python's `(?:^|/)tail$`.
fn at_basename(path: &str, tail: &str) -> bool {
    path.strip_suffix(tail)
        .is_some_and(|head| head.is_empty() || head.ends_with('/'))
}

fn hint_matches(hint: &PathHint, path: &str) -> bool {
    match hint {
        PathHint::Literal(literal, _) => path.contains(literal),
        PathHint::Segment(segment, _) => path
            .match_indices(segment)
            .any(|(index, _)| index == 0 || path[..index].ends_with('/')),
        PathHint::Basename(name, _) => at_basename(path, name),
        PathHint::TestFile(_) => TEST_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)),
        PathHint::ExtensionsIndex(_) => EXTENSIONS_INDEX_SUFFIXES
            .iter()
            .any(|suffix| at_basename(path, suffix)),
    }
}

fn hint_key(hint: &PathHint) -> &'static str {
    match hint {
        PathHint::Literal(_, key)
        | PathHint::Segment(_, key)
        | PathHint::Basename(_, key)
        | PathHint::TestFile(key)
        | PathHint::ExtensionsIndex(key) => key,
    }
}

/// Python's `str(value)` for the value kinds a finding field can hold.
///
/// `None` means Python's `if not value` would skip the value. Containers and
/// non-integral numbers are rejected: Python classifies them from `repr`, which
/// this port does not reproduce, and no finding field is ever one of those.
fn scalar_text(value: &Value) -> Result<Option<String>, OpsError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(true) => Ok(Some("True".to_owned())),
        Value::Bool(false) => Ok(None),
        Value::String(text) => Ok((!text.is_empty()).then(|| text.clone())),
        Value::Number(number) => number
            .as_i64()
            .map(|value| Some(value.to_string()))
            .ok_or_else(|| {
                OpsError::invalid_request("values must not contain non-integral numbers")
            }),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(
            "values must be strings, integers or booleans",
        )),
    }
}

/// `normalize_finding_text`: cleaned, deduplicated parts joined and lowercased.
pub fn normalize_finding_text(values: &[Value]) -> Result<String, OpsError> {
    let mut parts: Vec<String> = Vec::new();
    for value in values {
        let Some(text) = scalar_text(value)? else {
            continue;
        };
        let cleaned = strip_coderabbit_header(&text);
        if !cleaned.is_empty() && !parts.contains(&cleaned) {
            parts.push(cleaned);
        }
    }
    let joined = collapse_space_str(&parts.join(" "));
    Ok(strip_space(&joined).to_lowercase())
}

/// `_path_hint`: the first string value that names a path decides.
pub fn path_hint(values: &[Value]) -> Option<(&'static str, String)> {
    for value in values {
        let Some(text) = value.as_str() else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let normalized = strip_space(&text.replace('\\', "/")).to_lowercase();
        if normalized.is_empty() || (!normalized.contains('/') && !normalized.contains('.')) {
            continue;
        }
        if let Some(hint) = PATH_HINTS
            .iter()
            .find(|hint| hint_matches(hint, &normalized))
        {
            return Some((hint_key(hint), normalized));
        }
    }
    None
}

/// The document `classify_guardrail` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    /// The resolved guardrail key, `unclassified` when nothing decides.
    pub key: String,
    /// The table terms that matched, in table order.
    pub matches: Vec<String>,
    /// Whether an `IMMEDIATE_RISK_TERMS` entry is present.
    pub immediate_candidate: bool,
    /// The immediate-risk terms that matched, in table order.
    pub immediate_matches: Vec<String>,
}

impl Classification {
    /// Python's dict, with the same key set and order.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "normalized_guardrail_key": self.key,
            "classification_matches": self.matches,
            "immediate_candidate": self.immediate_candidate,
            "immediate_risk_matches": self.immediate_matches,
        })
    }
}

/// `classify_guardrail`: highest match count, ties to the lowest table index.
pub fn classify(values: &[Value]) -> Result<Classification, OpsError> {
    let text = normalize_finding_text(values)?;
    let mut best: Option<(usize, usize, &'static str, Vec<String>)> = None;
    for (index, (key, terms)) in GUARDRAIL_RULES.iter().enumerate() {
        let matches: Vec<String> = terms
            .iter()
            .filter(|term| text.contains(**term))
            .map(|term| (*term).to_owned())
            .collect();
        if matches.is_empty() {
            continue;
        }
        let better = match &best {
            None => true,
            Some((count, best_index, _, _)) => {
                matches.len() > *count || (matches.len() == *count && index < *best_index)
            }
        };
        if better {
            best = Some((matches.len(), index, key, matches));
        }
    }
    let (key, matches) = match best {
        Some((_, _, key, matches)) => (key.to_owned(), matches),
        None => match path_hint(values) {
            Some((key, normalized)) => (key.to_owned(), vec![format!("path:{normalized}")]),
            None => (UNCLASSIFIED.to_owned(), Vec::new()),
        },
    };
    let immediate_matches: Vec<String> = IMMEDIATE_RISK_TERMS
        .iter()
        .filter(|term| text.contains(**term))
        .map(|term| (*term).to_owned())
        .collect();
    Ok(Classification {
        key,
        matches,
        immediate_candidate: !immediate_matches.is_empty(),
        immediate_matches,
    })
}
