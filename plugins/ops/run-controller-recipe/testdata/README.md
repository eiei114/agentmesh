# Controller recipe result-projection parity fixtures

Each input file holds the three already-collected audit payloads
(`stalled`, `health`, `lane`) and the two `ctx.record` values
(`metrics_records`) in the order the Python recipe records them. The expected
document is the exact result dict returned by `workflow_audit` in the vault's
`run-controller-recipe.py`, including `result()`'s defaults
(`schema_version`, `ok`, `needs_ai`) and its own `reason`.

The generator replaces `ctx.script()` and `ctx.record()` with the synthetic
payloads and never calls the recipe entry point, `main()`, a collector, an
audit script, the Multica CLI, git or the network. Fixture IDs, lane names and
codes are synthetic; they carry no real IDs, paths, credentials or artifacts.

From the repository root, set `VAULT_ROOT` to the notes checkout and run:

```sh
python -B plugins/ops/run-controller-recipe/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-run-controller-recipe --test parity
```

Covered cases:

- `empty-reports` — every report empty; Python's key defaults (`count` 0,
  empty action lists, empty finding codes, `{}` lane blocker) and the result
  defaults.
- `finding-code-kind-fallback` — `code or kind`, including empty string, null
  and a falsey code falling back to `kind`, plus a missing `kind` yielding
  `null`.
- `action-list-counts` — nonzero `applied_comments`,
  `applied_status_reconciliation` and `applied_reroutes`, with an alerting lane
  and no blocker.
- `lane-blocker` — a lane blocker passes through unchanged while
  `execution_lane_alert` stays a boolean.
