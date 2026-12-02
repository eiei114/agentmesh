# Python parity fixtures

These requests are synthetic and cover `alert-direct-tick-health.py` as the
vault runs it, plus the request boundary. They contain no real controller
ledger, audit, state or Multica identifiers: every timestamp, repository and
issue key is made up.

From the repository root, set `VAULT_SCRIPTS` to the vault's
`4_Project/Multica-Agent-Strategy/Scripts` and regenerate the expected JSON
with Python (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/direct-tick-alert/testdata/generate_expected.py "$VAULT_SCRIPTS"
cargo test -p agentmesh-ops-direct-tick-alert --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/direct-tick-alert/testdata/generate_expected.py "$env:VAULT_SCRIPTS"
cargo test -p agentmesh-ops-direct-tick-alert --test parity
```

The generator imports `alert-direct-tick-health` itself and calls
`needs_alert`, `outage_key`, `flow_row`, `coverage_row`, `describe_gap` and
`card_text`. `flow_row` reads the flow-stall policy file and the work-queue
ledger: the generator writes a synthetic policy into a throwaway root and
points `repair-flow-stall.ledger_rows` at a throwaway ledger directory, so the
real `ledger_rows` runs over the synthetic `ticks-<YYYY-MM>.jsonl` lines and no
policy, ledger, audit or state file from the vault is read. `coverage_row` reads
the audit it is given from a throwaway file, or from a path that does not exist
for the missing-audit case. `cargo test` needs no Python and no vault checkout.

## Request boundary

`operation` selects the ported function:

| operation | request fields | result |
|---|---|---|
| `needs_alert` | `row` | boolean |
| `outage_key` | `row` | string |
| `flow_row` | `now`, `policy`, `ledger_rows`, `native_seen` | controller row |
| `coverage_row` | `now`, `audit` | controller row |
| `describe_gap` | `gap` | string |
| `card_text` | `row`, `next_action` | `[title, action, body]` |

`policy` is the decoded `Registry/flow-stall-repair-policy.json`; only
`stall_minutes` and `owner_alert_hours` are read. `stall_minutes` is the
integer the policy schema writes; a fractional value is rejected rather than
silently truncated. `ledger_rows` is exactly what
`repair-flow-stall.ledger_rows()` returned — the raw row plus `_at` — and the
port re-evaluates it through the already-ported
`agentmesh-ops-repair-flow-stall::flow_status`, the same function the Python
`flow_row` calls. `audit` is the decoded `review-coverage/latest.json`, or
`null` when the file is missing. `next_action` is the
`direct-tick-status.NEXT_ACTION[verdict]` the vault controller passes; only the
tick card shape uses it.

`now`, `native_seen`, `_at` and `checked_at` go through
`repair-flow-stall.parse_time()`'s grammar, which the shared `Stamp` parser
implements: CPython's `fromisoformat` spellings, the offset the value arrived
with kept, and a value without an offset read as UTC. `now` and `native_seen`
are required and optional respectively; an unreadable or non-string value is
`invalid_request`. `native_seen` is the state file's `native_work_seen_at`,
which the controller writes as `now.isoformat()`.

## Text parity

`describe_gap`'s fallback and the tick card body render
`json.dumps(..., ensure_ascii=False)`. `serde_json` keeps object keys sorted,
so the text matches Python when the Python dict was built in sorted key order.
The generator builds every gap and row it renders in sorted key order for that
reason. A row whose insertion order differs changes only the key order inside
the embedded JSON block, never the surrounding sentence, a value or the
decision. `ensure_ascii=False` is kept so the Japanese text, the full
`TICK_REPAIR`/`COVERAGE_NEXT_ACTION` text and any non-ASCII reason round-trip
byte for byte, and both slices the source applies (`[:160]` on a reason,
`[:2500]` on the embedded block) count code points, as Python does.
