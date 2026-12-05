# Managed-project resolution

This crate ports the resolution half of `managed_projects_registry.py`. The
registry half — the Markdown tables, `clean_cell`, `parse_table_after_heading`,
`validate_headers`, `parse_bool`, `normalize_multica_project_id`,
`validate_registry` and `load_managed_projects` — is already in
`plugins/ops/managed-projects-registry`. This slice adds the two functions that
were not ported, and only those:

- `projects_by_multica_id` — the `multica_project_id`-keyed view of a loaded
  registry, dropping every project whose normalized ID is empty.
- `resolve_managed_project` — resolve an issue by its metadata `project_key`
  first, then by its `project_id` through the precomputed index, and return
  `None` when neither matches.

The project record here repeats the field names of
`agentmesh_ops_managed_projects_registry::ManagedProject`, so the registry
crate's output is this crate's request with no conversion step. Neither crate
depends on the other: a port slice stays reviewable and reversible on its own.

Resolving a project is a read-only decision. Nothing here reads the registry,
writes a ledger, or touches the vault, and there is no filesystem or network
access — the caller loads the registry and passes what it loaded.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. `op` names the Python function; the remaining
fields are its arguments, so a shadow comparison against the Python module is a
plain JSON comparison.

| `op` | Request fields | Result |
| --- | --- | --- |
| `projects_by_multica_id` | `projects` | the ID index as an object |
| `resolve_managed_project` | `issue`, `projects`, optional `project_key`, optional `projects_by_id` | the resolved project record, or `null` |

`projects` and `projects_by_id` are objects keyed by `project_key` whose values
are full managed-project records; a partial record is rejected rather than
defaulted, because the registry always emits all twelve fields.

## Python behaviours that are kept

- `project_key` is stripped before the lookup, so `"   "` skips the key branch
  and never matches a blank row. A key the registry does not hold falls through
  to the ID branch instead of failing.
- The ID branch uses `str(issue.get("project_id") or "")`, so `null`, `""` and a
  missing `project_id` all look up the empty string. A padded ID is a different
  key: it is not stripped.
- The index is keyed by `multica_project_id` and excludes empty IDs, so an
  empty-string `project_id` in the issue can never resolve — not even to a
  project whose own ID normalized away.
- A caller-supplied `projects_by_id` wins over the computed index, and is never
  completed from `projects`: an index missing a key returns `null` rather than
  falling back to the ID branch's own index.

## Known boundaries

- A repeated `multica_project_id` resolves to the project with the greatest
  `project_key` in code point order. Python's dict comprehension keeps the last
  project it iterates, which is insertion order; a JSON object has no iteration
  order, so the port pins sorted order. `load_managed_projects` does not check
  for duplicate IDs, and no real registry holds one.
- A non-scalar `issue.project_id` — an object or a non-empty array — is an
  `invalid_request` here, where Python's `str()` would render its `repr`. A real
  payload carries a string, a `null` or nothing at all; both sides agree on
  those, and on booleans and numbers.
- Python's `str.strip()` and Rust's `trim()` agree on ASCII and the common
  Unicode spaces. The few control characters Python's `str.isspace()` also
  accepts (`\x1c`-`\x1f`) are not trimmed here.

See [fixture regeneration](testdata/README.md) for the exact command behind
every input and expected file.
