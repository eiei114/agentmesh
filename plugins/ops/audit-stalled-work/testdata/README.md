# Python parity fixtures

Each `<case>.input.json` is one stdio request for
`agentmesh-ops-audit-stalled-work`:

```json
{"issue": {...}, "runs": [...], "reason": "todo_has_running_run", "limit": 240}
```

`issue` and `runs` are synthetic Multica-shaped records: no real issue IDs,
run IDs, people or vault paths appear in them. `limit` is optional and only
present on the case that exercises a non-default excerpt limit.

Each `<case>.expected.json` is the JSON document produced from the Python
implementation, so `check_parity` compares the port against Python directly.
For one request the expected document is

```python
{
    "latest_run": latest_run(request["runs"]),
    "output_excerpt": run_output_excerpt(run, limit=request.get("limit", 240)),
    "root_cause": infer_root_cause(request["issue"], run, request["reason"]),
}
```

The cases cover the acceptance criteria: no run, the `created_at` fallback and
first-wins ties in `latest_run`, stdout/stderr normalization, the 240-character
Unicode excerpt boundary (including astral characters), a non-default limit,
explicit and missing failed-run errors, and completed runs with empty and
non-empty output.

## Regenerating

From the repository root, with `VAULT_ROOT` pointing at the notes checkout:

```sh
python -B plugins/ops/audit-stalled-work/testdata/generate_inputs.py
python -B plugins/ops/audit-stalled-work/testdata/generate_expected.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-audit-stalled-work --test parity
```

`generate_inputs.py` writes the request files (hand-authored here, checked in);
`generate_expected.py` loads the vault's `audit-stalled-work.py` and rewrites
every expected file from it. Expected files are never edited by hand.
