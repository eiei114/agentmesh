# Vault stewardship parity

From the repository root in Git Bash, the exact generation command used was:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts" python plugins/ops/vault-steward/testdata/generate_expected.py
```

If the vault checkout is elsewhere, set `PYTHONPATH` to its directory containing
`vault_steward.py`. The generator imports `vault_steward` and calls only the
functions this crate ports, never the Python CLI. Root placeholders are single
path components, so Python `str(Path(root))` produces the same text on Windows
and Unix. All paths and metadata are synthetic.

`git` is required for the two `list-conflicted-paths-*` cases: the module
reads unmerged paths from a repository, so the generator builds a throwaway one
in a temporary directory, writes its `git status --porcelain` text as the
request and the module's own return value as the expected result. Nothing in
the vault is read or written.

Then compare with the port:

```sh
cargo test -p agentmesh-ops-vault-steward --test parity
```

`cargo test` needs no Python and no vault checkout.

## Shape

Each input is one stdio request. A request without `op` is `build_result`, as
before: `root` is already-rendered text, and each `plans` entry supplies
`bucket_id`, `files`, and `message`. Counts are derived from the supplied
arrays. The shaper does not sort, deduplicate, discover paths, or infer
commit/push outcomes (including for dry runs).

Every other case carries an `op` naming the Python function, and the expected
file is its return value — or, for a rejected decision, its `RuntimeError`
message as `{"error": {"kind": "failed", "message": "..."}}`, or `null` when
the Python function returns `None`.

## Case map

- `build_result` (no `op`): empty and populated dry-run commits, normal
  commits, deferred push, skipped buckets, and errors with missing, null, empty
  or populated conflict lists.
- `normalize_repo_path`: `normalize-repo-path-windows`,
  `normalize-repo-path-keeps-dot-and-double-slash` (only backslashes change, so
  `./notes//note.md` stays as written) and `normalize-repo-path-empty`.
- `validate_repo_path`: `validate-repo-path-accepted` and
  `validate-repo-path-parent-part` reuse `test_validate_repo_path_rejects_escape`
  in `test_vault_split_commit.py`; `validate-repo-path-windows-separators`,
  `-tidies-parts`, `-trailing-separator` and `-empty` cover the posix spelling;
  `-nested-parent`, `-parent-only` and `-drive-absolute` the unsafe forms; and
  `-rooted` and `-drive-relative` the two escape forms.
- `push_deferred_reason`: `push-deferred-inside-guard`,
  `-default-guard-hours`, `-guard-zero`, `-guard-negative`,
  `-guard-boundary` (exactly the guard is outside it), `-age-outside-guard`,
  `-no-state`, `-empty-timestamp`, `-null-timestamp`,
  `-unparseable-timestamp`, `-naive-timestamp`, `-offset-now`,
  `-fractional-guard` (the `1.5h` spelling), `-future-timestamp` and
  `-partial-minute` (a fractional minute still floors).
- `validate_worktree_scope`: `validate-worktree-scope-accepted` proves a
  permitted scope; `-empty` and `-null` reuse
  `test_refuses_unscoped_runs_and_runtime_paths`'s first message and
  `-agents-md` its second; `-excluded-glob`, `-excluded-exact`
  and `-excluded-prefix` cover the vault helper's own exclusions;
  `-multica-dir`, `-pi-skills`, `-opencode-skills`, `-feedback-events`,
  `-review-lessons` and `-guardrail-evidence` each cover one refused prefix;
  `-claude-md` covers the second runtime file; and `-near-miss` proves
  `docs/AGENTS.md` and `.multica-notes/` are permitted.
- `list_conflicted_paths`: `list-conflicted-paths-unmerged-merge` holds a merge
  with `UU`, `DU` and `AA` entries beside a modified file and an untracked file,
  and `list-conflicted-paths-clean-checkout` the same near-misses with no
  unmerged entry.
- `format_integrate_failure`: `format-integrate-failure-rebase-aborted` reuses
  `test_rebase_conflict_message_records_that_automatic_rebase_was_aborted` in
  `test_vault_split_commit.py`; `-merge-conflict` and `-exactly-twenty` cover
  the plain rebase wording and the list boundary; `-many-conflicts` the
  ` (+2 more)` suffix; and `-no-conflicts` and `-null-conflicts` the integrate
  message with no conflict list.

## Cases only the Rust tests can hold

- An empty, short or unmerged-looking porcelain line (`""`, `"UU"`, `"AD "`),
  because Python is handed a repository rather than text.
- Every wrong-typed argument, because Python raises `TypeError`/`AttributeError`
  instead of returning something to compare.
- The `%g` spellings a fixture cannot force into a useful message
  (`1e-05`, `1e+06`, `1.23457e+06`), asserted directly in `tests/parity.rs`.
