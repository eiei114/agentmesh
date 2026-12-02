# Disposable baseline parity fixtures

Each input is one request describing the values Python reads from Git for a
candidate agent task-branch tip: `subject`, `tree` and `parents` come from
`git show -s --format=%s%n%T%n%P`; `parent_is_ancestor` is
`is_ancestor(root, parents[0], refs/remotes/origin/main)`; `parent_tree` is
`git rev-parse parents[0]^{tree}`. The expected document is the JSON boolean
returned by `vault-worktree-maintenance.py::disposable_baseline`.

The generator calls that predicate only. It replaces `run_git` and
`is_ancestor` with a fake Git adapter that answers from the request, so the
generator needs no repository, uses no fake fixture repo, and never calls
`maintain`, `sync_and_prune`, `checked_out_branches`, `multica_worktree_lock`
or the Multica CLI. The fake raises when Python reaches a value the fixture does
not supply, which proves the earlier short-circuit instead of hiding it.

From the repository root in Git Bash, the exact command used was:

```sh
PYTHONDONTWRITEBYTECODE=1 python -B plugins/ops/vault-worktree-maintenance/testdata/generate_expected.py "/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
```

If the vault checkout is elsewhere, pass its `4_Project/Multica-Agent-Strategy/Scripts`
directory holding `vault-worktree-maintenance.py`. Then run:

```sh
cargo test -p agentmesh-ops-vault-worktree-maintenance --test parity
```

All subjects, object IDs and roots are synthetic: no real IDs, paths,
credentials or artifacts. Cases mirror the vault's `test-vault-worktree-maintenance.py`
baseline construction: `empty-baseline` is the `EMPTY_BASELINE` commit made with
`git commit --allow-empty`, `replayed-dirty-baseline` is the dirty-worktree
baseline the tests create, `root-commit-zero-parents` and
`merge-commit-two-parents` cover the parent-count rule, `non-ancestor-parent`
covers a parent outside `origin/main`, and `changed-parent-tree` covers a
baseline commit that really changed files. `subject-hyphen-instead-of-em-dash`
and `subject-trailing-space` pin the exact `EMPTY_BASELINE` match, and
`parent-tree-trailing-newline` pins Python's `.strip()` on `rev-parse` output.

The Rust library and stdio binary are pure: they perform no Git, filesystem,
network, Multica or branch-deletion operations. Crate tests additionally prove
the short-circuit order and that a request which Python would have needed a
value for is rejected instead of answered with `false`.
