//! `repo_identity.canonical_github_url`, ported for the managed review predicates.
//!
//! GitHub keeps redirecting a renamed repository's old name, so a stored
//! `source_pr_url` and a fresh `repair_artifact_url` can name the same
//! repository by two spellings. Strict comparisons canonicalize both sides and
//! never loosen the owner allowlist, the scheme or the host.

/// Old `owner/name` (lowercase) -> current `owner/name`. The Python registry
/// keeps every old name whose URL GitHub still redirects.
const RENAMED_REPOS: [(&str, &str); 1] = [("eiei114/agentmesh-private", "eiei114/agentmesh")];

const PREFIXES: [&str; 2] = ["https://github.com/", "git@github.com:"];

/// Rewrite a renamed repository inside a GitHub https/ssh URL and keep the rest.
///
/// The remainder (`.git`, `/pull/12`, a trailing slash) is preserved as given;
/// callers keep doing their own stripping. Non-GitHub input is unchanged.
#[must_use]
pub fn canonical_github_url(url: &str) -> String {
    let Some((prefix, rest)) = split_prefix(url) else {
        return url.to_owned();
    };
    let Some((owner, after_owner)) = split_owner(rest) else {
        return url.to_owned();
    };
    let Some((name, dot_git, tail)) = split_name(after_owner) else {
        return url.to_owned();
    };
    let slug = format!("{owner}/{name}");
    let current = canonical_repo_slug(&slug);
    if current == slug {
        return url.to_owned();
    }
    format!("{prefix}{current}{dot_git}{tail}")
}

/// The current `owner/name` for a renamed slug (case-insensitive); else unchanged.
#[must_use]
pub fn canonical_repo_slug(slug: &str) -> String {
    let lower = slug.to_lowercase();
    RENAMED_REPOS
        .iter()
        .find(|(old, _)| *old == lower)
        .map_or_else(|| slug.to_owned(), |(_, current)| (*current).to_owned())
}

/// The matched URL prefix, spelled as the input spells it.
fn split_prefix(url: &str) -> Option<(&str, &str)> {
    PREFIXES
        .iter()
        .find_map(|prefix| {
            url.get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|head| (head, &url[prefix.len()..]))
        })
        .filter(|(head, _)| !head.is_empty())
}

/// `([^/:]+)/`: the owner and the text after its separator.
fn split_owner(rest: &str) -> Option<(&str, &str)> {
    let end = rest.find(['/', ':'])?;
    if end == 0 || rest.as_bytes().get(end) != Some(&b'/') {
        return None;
    }
    Some((&rest[..end], &rest[end + 1..]))
}

/// `([^/]+?)(\.git)?(?=/|$)`: the repository name, the `.git` spelling and the tail.
///
/// The name group is lazy and the optional `.git` is greedy, so the shortest
/// name is tried first and, for each name length, the `.git` spelling before the
/// bare one.
fn split_name(rest: &str) -> Option<(&str, &str, &str)> {
    for end in 1..=rest.len() {
        if !rest.is_char_boundary(end) {
            continue;
        }
        let name = &rest[..end];
        if name.contains('/') {
            return None;
        }
        let tail = &rest[end..];
        if let Some(after) = tail.strip_prefix(".git") {
            if after.is_empty() || after.starts_with('/') {
                return Some((name, ".git", after));
            }
        }
        if tail.is_empty() || tail.starts_with('/') {
            return Some((name, "", tail));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_repository_keeps_the_tail() {
        assert_eq!(
            canonical_github_url("https://github.com/eiei114/agentmesh-private/pull/12"),
            "https://github.com/eiei114/agentmesh/pull/12"
        );
        // Only the repository name is rewritten; the tail, `.git` included, is kept.
        assert_eq!(
            canonical_github_url("https://github.com/eiei114/agentmesh-private/pull/12.git"),
            "https://github.com/eiei114/agentmesh/pull/12.git"
        );
        assert_eq!(
            canonical_github_url("https://github.com/eiei114/agentmesh-private.git"),
            "https://github.com/eiei114/agentmesh.git"
        );
        assert_eq!(
            canonical_github_url("git@github.com:EIEI114/AgentMesh-Private.git"),
            "git@github.com:eiei114/agentmesh.git"
        );
    }

    #[test]
    fn current_and_foreign_urls_are_unchanged() {
        for url in [
            "https://github.com/eiei114/agentmesh/pull/12",
            "https://github.com/other/agentmesh-private/pull/12",
            "https://github.com.example/eiei114/agentmesh-private/pull/12",
            "https://github.com/agentmesh-private",
            "https://github.com/eiei114",
            "",
        ] {
            assert_eq!(canonical_github_url(url), url);
        }
    }
}
