# Vault evidence router parity fixtures

The expected files are generated from the vault's `vault_evidence_router.py`.
Each `<name>.input.json` is a stdio request with an `op` field (`classify`,
`build_compile_command` or `evaluate_route`); the generator calls the matching
Python function directly and writes `<name>.expected.json`. It never runs
`agentmesh`, never reads a real vault note and writes only these expectation
files.

From the repository root:

```sh
python plugins/ops/vault-evidence-router/testdata/generate_expected.py
```

The generator imports `vault_evidence_router.py` (and its sibling
`mise_tools.py`) from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

How each op is produced:

- `classify` -> `classify_query(query).__dict__`.
- `build_compile_command` -> `build_compile_command(...)` with `PurePosixPath`
  arguments, so the synthetic root is never touched and the output does not
  depend on the host OS.
- `evaluate_route` -> `route_query(...)` against a temporary synthetic root. The
  contract file exists only when the input says `contract_exists`; the
  executable is `agentmesh-test` when the input says `agentmesh_available` and
  empty otherwise; a fake runner returns the recorded `runner` outcome
  (`completed` with `returncode` and `stdout`, `timeout`, or `start_failed`).

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: no real vault path, private query text or
Multica ID appears in them. A `build_compile_command` request whose
`query_path` is outside `root` raises `ValueError` in Python and is an
`invalid_request` here; it has no fixture because Python produces no output
document for it, and `tests/parity.rs` covers it.

## Reused vault cases

| Vault test | Fixtures |
| --- | --- |
| `test_routes_decision_evidence_intent` | `classify-vault-case-decision-with-reviewed-scope` |
| `test_keeps_ambiguous_decision_outside_reviewed_namespace_on_qmd` | `classify-vault-case-decision-without-reviewed-scope` |
| `test_routes_agent_run_evidence_intent` | `classify-vault-case-agent-run-intent` |
| `test_keeps_general_search_on_qmd` | `classify-vault-case-general-search` |
| `test_compile_uses_internal_query_file_then_deletes_it` | `route-vault-case-valid-forced-decision` (the temp file lifecycle stays in the vault wrapper) |
| `test_missing_agentmesh_requests_qmd_fallback` | `route-vault-case-agentmesh-unavailable` |
| `test_agentmesh_start_failure_requests_qmd_fallback` | `route-vault-case-start-failed` |

## Additional fixtures

- `classify-decision-marker-NN-{unscoped,scoped}` (13 markers),
  `classify-agent-run-marker-NN` (10) and
  `classify-scope-marker-NN[-without-decision]` (10) pin every entry of
  `DECISION_MARKERS`, `AGENT_RUN_MARKERS` and `REVIEWED_SCOPE_MARKERS`, in list
  order, including the Japanese markers.
- The other `classify-*` fixtures pin AgentRun-over-Decision precedence, ASCII
  casing, whitespace normalization, `casefold` expansions (`K` Kelvin sign,
  `ſ`, `ß`, the `ﬀ` ligature), substring matching and empty queries.
- `build-*` fixtures pin the 17-element argument order, root-relative query
  paths and the default namespace.
- `route-*` fixtures cover every branch of `route_query`: qmd for a non-evidence
  decision, `caller_forced_evidence` (including an empty `force_kind`, which is
  falsy in Python), `contract_not_found`, `agentmesh_unavailable`,
  `agentmesh_compile_failed` with `exit_code`, `agentmesh_invalid_json`,
  `agentmesh_invalid_packet`, `agentmesh_timeout`, `agentmesh_start_failed`, and
  valid packets with evidence, empty, missing, null and non-list `evidence`,
  with hybrid and non-hybrid `mode_used`.
