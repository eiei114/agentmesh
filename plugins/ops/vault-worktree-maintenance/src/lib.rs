//! Offline port of `vault-worktree-maintenance.py::disposable_baseline`.
//!
//! The Python predicate classifies an agent task branch tip as a disposable
//! baseline: a commit whose subject is the exact `EMPTY_BASELINE` marker, that
//! has exactly one parent reaching `origin/main`, and whose tree equals that
//! parent's tree. This crate reproduces that decision from values the caller has
//! already collected. It never runs Git, syncs the vault, deletes branches,
//! looks up Multica resources or touches the network; those stay in the vault
//! wrapper (`sync_and_prune`, `maintain`) until a separate owner decision
//! switches a controller.

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::Value;

/// Exact subject of an empty baseline commit, as Python defines it. The dash is
/// U+2014 EM DASH; a hyphen, en dash or spacing difference must not match.
pub const EMPTY_BASELINE: &str = "chore(agent): baseline \u{2014} the task worktree started here";

/// The values Python reads from Git for one candidate task-branch tip.
///
/// `subject`, `tree` and `parents` are required: Python always parses them from
/// `git show -s --format=%s%n%T%n%P`. `parent_is_ancestor` and `parent_tree`
/// describe the single parent and are only read after the subject and parent
/// count match, exactly like Python's short-circuit order.
#[derive(Debug, Clone, Deserialize)]
pub struct BaselineCommit {
    /// Commit subject (`%s`). Matched exactly against [`EMPTY_BASELINE`].
    pub subject: String,
    /// Commit tree object ID (`%T`).
    pub tree: String,
    /// Parent object IDs (`%P`, already split on whitespace).
    #[serde(default)]
    pub parents: Vec<String>,
    /// `is_ancestor(parents[0], origin/main)` result. Required once the subject
    /// matched and the commit has exactly one parent.
    #[serde(default)]
    pub parent_is_ancestor: Option<bool>,
    /// Parent tree object ID from `rev-parse <parent>^{tree}`. Trailing
    /// whitespace is trimmed as Python's `.strip()` does.
    #[serde(default)]
    pub parent_tree: Option<String>,
}

/// Classify one commit as a disposable baseline, in Python's check order.
///
/// Returns `Ok(false)` as soon as any earlier condition fails, so a request
/// only needs the ancestry result and parent tree when Python would have
/// reached them. A request missing a value that is actually needed is
/// rejected instead of silently answering `false`.
pub fn disposable_baseline(commit: &BaselineCommit) -> Result<bool, OpsError> {
    if commit.subject != EMPTY_BASELINE {
        return Ok(false);
    }
    let [parent] = commit.parents.as_slice() else {
        return Ok(false);
    };
    if parent.is_empty() {
        return Err(OpsError::invalid_request(
            "parents must not contain empty IDs",
        ));
    }
    let ancestor = commit.parent_is_ancestor.ok_or_else(|| {
        OpsError::invalid_request(
            "parent_is_ancestor is required when the baseline subject matched and the commit has exactly one parent",
        )
    })?;
    if !ancestor {
        return Ok(false);
    }
    let parent_tree = commit.parent_tree.as_deref().ok_or_else(|| {
        OpsError::invalid_request(
            "parent_tree is required when the parent is an ancestor of origin/main",
        )
    })?;
    Ok(parent_tree.trim() == commit.tree)
}

/// Process one JSON request for the ops-kit stdio adapter.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let commit = serde_json::from_value::<BaselineCommit>(request)
        .map_err(|err| OpsError::invalid_request(format!("invalid baseline request: {err}")))?;
    Ok(Value::Bool(disposable_baseline(&commit)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(subject: &str, parents: &[&str]) -> BaselineCommit {
        BaselineCommit {
            subject: subject.to_owned(),
            tree: "tree-a".to_owned(),
            parents: parents.iter().map(ToString::to_string).collect(),
            parent_is_ancestor: Some(true),
            parent_tree: Some("tree-a".to_owned()),
        }
    }

    #[test]
    fn matching_empty_baseline_is_disposable() {
        assert_eq!(
            disposable_baseline(&commit(EMPTY_BASELINE, &["parent-a"])),
            Ok(true)
        );
    }

    #[test]
    fn exact_subject_match_is_required() {
        let near_miss = EMPTY_BASELINE.replace('\u{2014}', "-");
        assert_ne!(near_miss, EMPTY_BASELINE);
        assert_eq!(
            disposable_baseline(&commit(&near_miss, &["parent-a"])),
            Ok(false)
        );
        assert_eq!(
            disposable_baseline(&commit(
                &EMPTY_BASELINE.replace("baseline", "Baseline"),
                &["parent-a"]
            )),
            Ok(false)
        );
    }

    #[test]
    fn zero_or_two_parents_are_not_disposable() {
        assert_eq!(disposable_baseline(&commit(EMPTY_BASELINE, &[])), Ok(false));
        assert_eq!(
            disposable_baseline(&commit(EMPTY_BASELINE, &["parent-a", "parent-b"])),
            Ok(false)
        );
    }

    #[test]
    fn non_ancestor_parent_is_not_disposable() {
        let mut request = commit(EMPTY_BASELINE, &["parent-a"]);
        request.parent_is_ancestor = Some(false);
        assert_eq!(disposable_baseline(&request), Ok(false));
    }

    #[test]
    fn changed_parent_tree_is_not_disposable() {
        let mut request = commit(EMPTY_BASELINE, &["parent-a"]);
        request.parent_tree = Some("tree-b".to_owned());
        assert_eq!(disposable_baseline(&request), Ok(false));
        let mut trimmed = commit(EMPTY_BASELINE, &["parent-a"]);
        trimmed.parent_tree = Some("tree-a\n".to_owned());
        assert_eq!(disposable_baseline(&trimmed), Ok(true));
    }

    #[test]
    fn short_circuits_before_needing_parent_values() {
        let mut request = commit("unrelated commit", &["parent-a"]);
        request.parent_is_ancestor = None;
        request.parent_tree = None;
        assert_eq!(disposable_baseline(&request), Ok(false));
        request.subject = EMPTY_BASELINE.to_owned();
        request.parents = vec!["parent-a".to_owned(), "parent-b".to_owned()];
        assert_eq!(disposable_baseline(&request), Ok(false));
    }

    #[test]
    fn needed_parent_values_are_not_invented() {
        let mut request = commit(EMPTY_BASELINE, &["parent-a"]);
        request.parent_is_ancestor = None;
        assert_eq!(
            disposable_baseline(&request),
            Err(OpsError::invalid_request(
                "parent_is_ancestor is required when the baseline subject matched and the commit has exactly one parent"
            ))
        );
        request.parent_is_ancestor = Some(true);
        request.parent_tree = None;
        assert_eq!(
            disposable_baseline(&request),
            Err(OpsError::invalid_request(
                "parent_tree is required when the parent is an ancestor of origin/main"
            ))
        );
    }

    #[test]
    fn handle_returns_a_json_boolean() {
        let request = serde_json::json!({
            "subject": EMPTY_BASELINE,
            "tree": "tree-a",
            "parents": ["parent-a"],
            "parent_is_ancestor": true,
            "parent_tree": "tree-b",
        });
        assert_eq!(handle(request), Ok(Value::Bool(false)));
        let request = serde_json::json!({
            "subject": EMPTY_BASELINE,
            "tree": "tree-a",
            "parents": ["parent-a"],
            "parent_is_ancestor": true,
            "parent_tree": "tree-a",
        });
        assert_eq!(handle(request), Ok(Value::Bool(true)));
    }

    #[test]
    fn handle_rejects_a_non_object_or_missing_fields() {
        assert_eq!(
            handle(Value::Bool(true)).unwrap_err().kind,
            agentmesh_ops_kit::ErrorKind::InvalidRequest
        );
        assert_eq!(
            handle(serde_json::json!({"subject": EMPTY_BASELINE}))
                .unwrap_err()
                .kind,
            agentmesh_ops_kit::ErrorKind::InvalidRequest
        );
    }
}
