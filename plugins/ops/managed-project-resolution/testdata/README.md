# Managed-project resolution parity fixtures

Both the inputs and the expected outputs are generated from the vault
implementation, not authored by hand. From the repository root in Git Bash:

```bash
PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts \
python plugins/ops/managed-project-resolution/testdata/regenerate.py
cargo test -p agentmesh-ops-managed-project-resolution --test parity
```

`regenerate.py` imports `managed_projects_registry` for three calls, so no
controller, Multica call, git command or vault write runs:

- `load_managed_projects(root, Path("registry.md"))` builds the `projects`
  object of every input, from the Markdown of a registry crate fixture read at
  `plugins/ops/managed-projects-registry/testdata/<case>.input.json`. The
  registry join is therefore the registry crate's own Python-verified output,
  and its temporary write stays inside a Python temporary directory.
- `resolve_managed_project(issue, projects, *, project_key, projects_by_id)`
  and `projects_by_multica_id(projects)` produce the expected file for the
  matching request.

Fixtures are synthetic: two project UUIDs, project keys, `lead-a`/`lead-b`/
`lead-c` and `projects/*`/`issues/*` paths only. No real issue ID, agent name,
vault path or Multica payload appears, and `tests/parity.rs` asserts that.

## Reused Python cases

There is no `test_managed_projects_registry.py` in the vault: the resolution
functions are exercised from the selector tests. Three named cases in
`test_select_backlog_promotions_admission.py` (class
`SelectBacklogPromotionsAdmissionTests`) call them, and
`test-native-workflow-regression.py` pinpoints the first and third in its
`ADMISSION_TESTS` exclusion list, so they are the authority for this slice:

| Python case | What it pins | Cases here |
| --- | --- | --- |
| `test_resolve_managed_project_by_project_id` | a one-project registry resolved by `project_id` with an explicit `project_key=""` | `all-four-tables-by-id`, `all-four-tables-other-fields-ignored` |
| `test_incubator_issue_preflight_not_skipped_in_selector` | the registry joined by `load_managed_projects`, indexed by `projects_by_multica_id`, then resolved with `projects_by_id=` | `all-four-tables-caller-index-from-the-index`, `all-four-tables-project-index` |
| `test_prepare_todo_run_resolves_project_by_multica_project_id` | the same three-line resolution path for the Todo Runner | `all-four-tables-caller-index-from-the-index` |

The vault cases use the live registry, whose IDs, agent names and paths cannot
appear in a fixture. Each one is therefore re-run here over a synthetic
registry with the same shape, and the expected file is still Python's own
output for that request.

The registry join itself is reused rather than re-generated: the two registry
crate fixtures below were produced by `load_managed_projects` and already pin
the four-table join order and the `n/a` ID normalization.

| Registry fixture | Cases here |
| --- | --- |
| `all-four-tables` — all four tables, the join override order, and an `n/a` ID that normalizes to empty | `all-four-tables-key-first`, `all-four-tables-by-id`, `all-four-tables-empty-id-dropped`, `all-four-tables-absent-project-id`, `all-four-tables-null-project-id`, `all-four-tables-unknown-id`, `all-four-tables-other-fields-ignored`, `all-four-tables-whitespace-key`, `all-four-tables-trimmed-key`, `all-four-tables-unknown-key-falls-to-id`, `all-four-tables-caller-index-from-the-index`, `all-four-tables-caller-index-wins`, `all-four-tables-caller-index-missing-key`, `all-four-tables-project-index` |
| `single-backtick-cell` — the join whose only ID normalizes away | `single-backtick-cell-key-resolution`, `single-backtick-cell-project-index` |

The remaining registry fixtures (`escaped-pipe`, `missing-table`,
`header-mismatch`, `invalid-boolean`) fail inside `load_managed_projects`, which
the registry crate already pins: they never produce a projects object, so they
have no resolution case.

## What the cases cover

- **Key-first resolution**: a `project_key` that matches wins over a
  `project_id` that also resolves; an unknown key falls through to the ID
  branch; a padded key still matches; a whitespace-only key skips the key
  branch.
- **`project_id` absent, `null` and empty** all look up the empty string and
  resolve to `null`, as does an unknown UUID and an issue whose only other
  field is an issue key.
- **The dropped empty-ID entry**: `all-four-tables` holds `core` with an empty
  normalized ID, so an empty `project_id` resolves to nothing and
  `all-four-tables-project-index` contains only `build` and `portfolio`.
- **A caller-supplied index**: it wins over the computed one (a `build` ID
  resolving to `core` through it), an index built by `projects_by_multica_id`
  resolves as the selector tests do, and an empty supplied index returns `null`
  instead of falling back.
