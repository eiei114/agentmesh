//! `repo_identity.py`, ported: repository identity across GitHub renames.
//!
//! GitHub keeps redirecting a renamed repository's old name, so stored
//! metadata, receipts, PR links and old clones keep the old slug while new
//! resources, clone paths and PR URLs use the current one. Strict comparisons
//! canonicalize both sides through this crate, and never loosen the owner
//! allowlist, the scheme/host check or the exactly-one-repository rule.
//!
//! Named comparisons have no crate-local knowledge of a caller's allowlist:
//! [`canonical_github_url`] only rewrites a slug that the registry names, and
//! everything else — another owner, another host, another scheme, a name that
//! merely starts with a renamed one — is returned unchanged.

use std::collections::BTreeSet;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Old `owner/name` (lowercase) -> current `owner/name`.
///
/// GitHub redirects the old name, so an entry is never removed; the single
/// entry below stays as long as the redirect lives.
pub const RENAMED_REPOS: [(&str, &str); 1] = [("eiei114/agentmesh-private", "eiei114/agentmesh")];

/// The two URL prefixes the Python pattern accepts, in its alternation order.
const PREFIXES: [&str; 2] = ["https://github.com/", "git@github.com:"];

/// The optional `.git` suffix, matched case-insensitively and kept verbatim.
const DOT_GIT: &str = ".git";

/// The current `owner/name` for a renamed slug (case-insensitive); else unchanged.
#[must_use]
pub fn canonical_repo_slug(slug: &str) -> String {
    let lower = slug.to_lowercase();
    RENAMED_REPOS
        .iter()
        .find(|(old, _)| *old == lower)
        .map_or_else(|| slug.to_owned(), |(_, current)| (*current).to_owned())
}

/// Rewrite a renamed repository inside a GitHub https/ssh URL; keep everything else.
///
/// The remainder (`.git`, `/pull/12`, a trailing slash, a query and fragment)
/// is preserved as given; callers keep doing their own stripping. Non-GitHub
/// input, an `http://` scheme, a foreign host and a slug the registry does not
/// name are returned unchanged.
#[must_use]
pub fn canonical_github_url(url: &str) -> String {
    let Some(parts) = split_url(url) else {
        return url.to_owned();
    };
    let slug = format!("{}/{}", parts.owner, parts.name);
    let current = canonical_repo_slug(&slug);
    if current == slug {
        return url.to_owned();
    }
    format!(
        "{}{current}{}{}",
        parts.prefix, parts.dot_git, parts.remainder
    )
}

/// Every spelling of `url` that names the same repository, sorted.
///
/// The set is the input, its current name, and each old name that redirects to
/// the current slug. Use it to look up keys that were stored with an embedded
/// URL (scope tokens, dedupe keys); the order is Python's `sorted`, i.e. code
/// point order, so a mixed-case set compares equal member-for-member and
/// position-for-position.
#[must_use]
pub fn equivalent_github_urls(url: &str) -> Vec<String> {
    let current = canonical_github_url(url);
    let mut out = BTreeSet::new();
    out.insert(url.to_owned());
    out.insert(current.clone());
    if let Some(parts) = split_url(&current) {
        let slug = format!("{}/{}", parts.owner, parts.name).to_lowercase();
        for (old, new) in RENAMED_REPOS {
            if new.to_lowercase() == slug {
                out.insert(format!(
                    "{}{old}{}{}",
                    parts.prefix, parts.dot_git, parts.remainder
                ));
            }
        }
    }
    out.into_iter().collect()
}

/// True when two `owner/name` slugs name the same repository.
#[must_use]
pub fn same_repo(a: &str, b: &str) -> bool {
    canonical_repo_slug(a) == canonical_repo_slug(b)
}

/// True when two GitHub URLs are equal after canonicalizing renamed repositories.
#[must_use]
pub fn same_repo_url(a: &str, b: &str) -> bool {
    canonical_github_url(a) == canonical_github_url(b)
}

/// [`canonical_repo_slug`] for a JSON value: a non-string is returned unchanged.
///
/// Python guards the same way (`isinstance(slug, str)`), which is why a stored
/// `null` slug survives a canonicalization pass instead of becoming `""`.
#[must_use]
pub fn canonical_repo_slug_value(slug: &Value) -> Value {
    slug.as_str()
        .map_or_else(|| slug.clone(), |text| json!(canonical_repo_slug(text)))
}

/// [`canonical_github_url`] for a JSON value: a non-string is returned unchanged.
#[must_use]
pub fn canonical_github_url_value(url: &Value) -> Value {
    url.as_str()
        .map_or_else(|| url.clone(), |text| json!(canonical_github_url(text)))
}

/// [`equivalent_github_urls`] for a JSON value: a non-string yields itself alone.
#[must_use]
pub fn equivalent_github_urls_value(url: &Value) -> Vec<Value> {
    url.as_str().map_or_else(
        || vec![url.clone()],
        |text| {
            equivalent_github_urls(text)
                .into_iter()
                .map(Value::String)
                .collect()
        },
    )
}

/// [`same_repo`] for JSON values: Python compares the canonicalized values.
///
/// A non-string pair keeps Python's `==`: `null` and `null` are the same value,
/// and `null` never equals a string.
#[must_use]
pub fn same_repo_value(a: &Value, b: &Value) -> bool {
    canonical_repo_slug_value(a) == canonical_repo_slug_value(b)
}

/// [`same_repo_url`] for JSON values: a non-string input is never canonicalized.
#[must_use]
pub fn same_repo_url_value(a: &Value, b: &Value) -> bool {
    canonical_github_url_value(a) == canonical_github_url_value(b)
}

/// Handle one stdio request: `op` names the Python function, the remaining
/// field carries its arguments.
///
/// The response is that function's own return value, so a shadow comparison
/// against the Python module is a plain JSON comparison.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "canonical_repo_slug" => Ok(canonical_repo_slug_value(field(request, "slug")?)),
        "canonical_github_url" => Ok(canonical_github_url_value(field(request, "url")?)),
        "equivalent_github_urls" => Ok(Value::Array(equivalent_github_urls_value(field(
            request, "url",
        )?))),
        "same_repo" => Ok(json!(same_repo_value(
            field(request, "a")?,
            field(request, "b")?
        ))),
        "same_repo_url" => Ok(json!(same_repo_url_value(
            field(request, "a")?,
            field(request, "b")?
        ))),
        "renamed_repos" => Ok(json!(RENAMED_REPOS
            .iter()
            .map(|(old, current)| ((*old).to_owned(), json!(current)))
            .collect::<Map<String, Value>>())),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a Value, OpsError> {
    request
        .get(name)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} is required")))
}

/// The five groups of the Python pattern, as slices of the input.
struct UrlParts<'a> {
    /// `(https://github\.com/|git@github\.com:)`, spelled as the input spells it.
    prefix: &'a str,
    /// `([^/:]+)`, the owner.
    owner: &'a str,
    /// `([^/]+?)`, the repository name without the `.git` spelling.
    name: &'a str,
    /// `(\.git)?`, the suffix as matched (possibly `.GIT`), else empty.
    dot_git: &'a str,
    /// `(.*)`, everything after the suffix.
    remainder: &'a str,
}

/// Match `^(https://github\.com/|git@github\.com:)([^/:]+)/([^/]+?)(\.git)?(?=/|$)(.*)$`
/// with Python's `IGNORECASE | DOTALL`.
fn split_url(url: &str) -> Option<UrlParts<'_>> {
    let (prefix, rest) = split_prefix(url)?;
    let (owner, after_owner) = split_owner(rest)?;
    let (name, dot_git, remainder) = split_name(after_owner)?;
    Some(UrlParts {
        prefix,
        owner,
        name,
        dot_git,
        remainder,
    })
}

/// The matched prefix, spelled as the input spells it.
fn split_prefix(url: &str) -> Option<(&str, &str)> {
    PREFIXES.iter().find_map(|prefix| {
        let head = url.get(..prefix.len())?;
        head.eq_ignore_ascii_case(prefix)
            .then(|| (head, &url[prefix.len()..]))
    })
}

/// `([^/:]+)/`: the owner and the text after its separator.
fn split_owner(rest: &str) -> Option<(&str, &str)> {
    let end = rest.find(['/', ':'])?;
    if end == 0 || !rest[end..].starts_with('/') {
        return None;
    }
    Some((&rest[..end], &rest[end + 1..]))
}

/// `([^/]+?)(\.git)?(?=/|$)`: the name, the `.git` spelling and the remainder.
///
/// The name group is lazy and the optional `.git` is greedy, so the shortest
/// name is tried first and, for each name length, the `.git` spelling before
/// the bare one. Python's `$` also matches before a final newline, so a lone
/// trailing `\n` ends the name and stays in the remainder.
fn split_name(after_owner: &str) -> Option<(&str, &str, &str)> {
    for end in 1..=after_owner.len() {
        if !after_owner.is_char_boundary(end) {
            continue;
        }
        let name = &after_owner[..end];
        if name.contains('/') {
            return None;
        }
        let tail = &after_owner[end..];
        if let Some(after_git) = strip_dot_git(tail) {
            if ends_name(after_git) {
                return Some((name, &tail[..DOT_GIT.len()], after_git));
            }
        }
        if ends_name(tail) {
            return Some((name, "", tail));
        }
    }
    None
}

/// `.git` in any spelling, and the text after it.
fn strip_dot_git(tail: &str) -> Option<&str> {
    let head = tail.get(..DOT_GIT.len())?;
    head.eq_ignore_ascii_case(DOT_GIT)
        .then(|| &tail[DOT_GIT.len()..])
}

/// `(?=/|$)`: a separator, the end, or end-of-string before a final newline.
fn ends_name(tail: &str) -> bool {
    tail.is_empty() || tail.starts_with('/') || tail == "\n"
}
