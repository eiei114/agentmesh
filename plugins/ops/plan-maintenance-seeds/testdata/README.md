# Maintenance seed planner fixtures

From the AgentMesh repository root, with `VAULT_ROOT` set to the root of a
local source vault checkout, run this command in Bash to regenerate every
expected file:

```bash
python -B -X utf8 plugins/ops/plan-maintenance-seeds/testdata/generate_expected.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/plan-maintenance-seeds.py"
```

The generator calls the Python `select_starved(**request)` directly; it does
not run the planner CLI. No live registry, queue, or claim data is read. The
Rust parity tests need only the checked-in fixture pairs, not Python or a vault.

The stdio request uses the selector's argument names: `projects`, `issues`,
`policy`, and `max_projects`, with optional `depth`, `claimed`, and `supply`.
Provide string project keys/IDs, prefiltered backlog/todo issue rows, integer
`pending_local` counts, and already-loaded supply overrides keyed by project
key. Omitted `pending_local` is zero; omitted `workspace_exists` is true.
Raw policy uses `enabled` and arrays of ID rows; normalized policy uses an
array of focus IDs (a JSON representation of the Python set) and an object
keyed by paced IDs. Claims are only project keys: use an array or an object
whose values are ignored. No real issue IDs or vault paths are used in fixtures.

Cases cover raw and normalized focus/pacing, skip precedence, both forms of
human ownership, pending local supply, global depth and per-project depth/cap
overrides, priority and key ties, stable ordering for identical sort keys,
and deferred rows including zero and negative slice limits.
