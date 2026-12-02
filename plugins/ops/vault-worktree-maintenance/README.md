# Vault worktree maintenance

This crate ports the `disposable_baseline` predicate of the vault's
`vault-worktree-maintenance.py`. Python stays authoritative until a separate
owner decision switches the controller, and the sync/prune controller itself is
not ported here.

The Python predicate decides whether an agent task branch may be pruned: the
branch tip is a disposable baseline when all of these hold in order.

1. Its commit subject equals `EMPTY_BASELINE`, byte for byte
   (`chore(agent): baseline — the task worktree started here`, with U+2014 EM
   DASH). This is the commit the vault's `test-vault-worktree-maintenance.py`
   creates with `git commit --allow-empty -m maintenance.EMPTY_BASELINE`.
2. It has exactly one parent, so a root commit and a merge commit never qualify.
3. That parent is an ancestor of `refs/remotes/origin/main`.
4. The parent's tree equals the tip's tree, so the "baseline" commit contains no
   change.

The crate reproduces only that decision. Git execution, ancestry queries,
resource lookup, `sync_and_prune`, branch deletion and the Multica worktree lock
stay in the vault wrapper. The caller supplies the Git values; the crate never
opens a repository.

## Request

One JSON object describing the candidate tip:

| Field | Type | Meaning |
| --- | --- | --- |
| `subject` | string | `git show -s --format=%s` |
| `tree` | string | `%T` of the tip |
| `parents` | string array | `%P`, split on whitespace |
| `parent_is_ancestor` | boolean, optional | `is_ancestor(parents[0], origin/main)` |
| `parent_tree` | string, optional | `git rev-parse parents[0]^{tree}` |

`parent_is_ancestor` and `parent_tree` are only required when Python would read
them: after the subject matched and the commit has exactly one parent. A
request that omits a value Python would have needed is rejected with
`invalid_request` instead of answered `false`; a request that matches nothing
earlier needs neither. `parent_tree` is trimmed before comparison, matching
Python's `.strip()` on `rev-parse` output.

The result is the JSON boolean Python returns.

```json
{
  "subject": "chore(agent): baseline — the task worktree started here",
  "tree": "fixture-tree-a",
  "parents": ["fixture-parent-a"],
  "parent_is_ancestor": true,
  "parent_tree": "fixture-tree-a"
}
```

returns `true`, while the same request with `"subject"` written with an ASCII
hyphen returns `false`.

See `testdata/README.md` for the exact Python command that generated the checked
in expected files.
