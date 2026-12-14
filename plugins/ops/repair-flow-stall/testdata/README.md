# Python parity fixtures

The binary reads one JSON request and writes the document the Python function
returns. Every `<case>.input.json` names the call with `op`:

| `op` | call in `repair-flow-stall.py` | request fields |
| --- | --- | --- |
| `parse_time` | `parse_time(value)` | `value` |
| `load_policy` | `load_policy(root)` over an in-memory document | `policy` |
| `ledger_rows` | `ledger_rows(now, directory, hours)` | `now`, `files` (name → lines), `hours` (72) |
| `flow_status` | `flow_status(now, rows, stall_minutes)` | `now`, `rows` (with `_at`), `stall_minutes` (60) |
| `ai_owned` | `ai_owned(issue)` | `issue` |
| `eligible` | `eligible(issue, now, stale_hours, exclude_agents)` | `issue`, `now`, `stale_hours`, `exclude_agents` |
| `rank` | `sorted(issues, key=rank)` | `issues`, `open_ids` |

`ledger_rows` takes the ledger already read, as lines per file name
(`ticks-<YYYY-MM>.jsonl`); the two-month selection and the window stay in the
port. A month that is not supplied is skipped, exactly as an unreadable file is
skipped by Python. `flow_status` takes the list `ledger_rows` returned, so its
`_at` values arrive as ISO timestamps.

Every expected file is produced by the Python implementation, never written by
hand. From the repository root (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/repair-flow-stall/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/repair-flow-stall.py"
cargo test -p agentmesh-ops-repair-flow-stall --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/repair-flow-stall/testdata/generate_expected.py "$env:VAULT_SCRIPTS/repair-flow-stall.py"
cargo test -p agentmesh-ops-repair-flow-stall --test parity
```

The generator imports the module by path and rebuilds the call the request
names. `load_policy` and `ledger_rows` take a root or a directory in Python, so
the generator writes the request's synthetic content into a temporary directory
(one per case) and calls the function there. Nothing is read from the vault
besides the module.

Datetimes cannot be JSON: the generator projects a `datetime` to
`isoformat()` and a tuple to a list, which is the shape the port returns. `rank`
returns `keys` and `order` in the order `sorted(candidates, key=rank)` produces.
A request Python raises on becomes the failed document,
`{"error": {"kind": "failed", "message": <Python's message>}}`.

`cargo test` needs no Python and no vault checkout. Ledger rows, issues, agent
ids and policy lanes in the fixtures are synthetic.

## Case map

- `parse_time`: `parse-time-zulu`, `parse-time-naive`, `parse-time-offset`,
  `parse-time-invalid`, `parse-time-number`.
- `load_policy`: `policy-valid`; `policy-invalid-schema`,
  `policy-missing-lanes` (`invalid_flow_stall_policy`);
  `policy-max-new-per-tick`, `policy-max-open-jobs`,
  `policy-max-attempts-zero` (each ceiling);
  `policy-int-literal` (`int()` on a bad literal);
  `policy-window-stall`, `policy-window-hold` (`:window`),
  `policy-window-missing-stall`, `policy-window-missing-hold` (an absent key
  compares as `0`, so it also returns `:window`), `policy-window-type`
  (Python's `TypeError` text); `policy-coerced-numbers`
  (a string, a float and a bool are accepted through `int()`).
- `ledger_rows`: `ledger-two-months` (the window reaches two months, a third
  month holding an in-window row is not read, an offset row keeps its offset),
  `ledger-window-edge` (exactly 72 hours is inside, one microsecond earlier is
  not), `ledger-malformed-lines` (unreadable JSON, a missing `started_at`, an
  unreadable `started_at`), `ledger-empty`, `ledger-default-hours`.
- `flow_status`: `flow-no-ledger`; `flow-just-below-threshold` (59 minutes) and
  `flow-at-threshold` (60); `flow-repair-dispatch-ignored` (the newest row is a
  stall-repair dispatch); `flow-fanout-dispatch-flows`;
  `flow-never-flowed` (no row ever started work, `last_work_at` is null);
  `flow-ticks-in-window`.
- `ai_owned`: `ai-owned-explicit`, `ai-owned-legacy-agent`,
  `ai-owned-member`, `ai-owned-unassigned`, `ai-owned-unknown-owner`.
- `eligible`: one case per skip reason (`eligible-status`,
  `eligible-not-ai-owned`, `eligible-standing-owner`,
  `eligible-controller-job-family`, `eligible-controller-job-queue-title`,
  `eligible-controller-job-stall-repair-title`, `eligible-not-held`,
  `eligible-protected-flag`, `eligible-protected-scope-release-lane`,
  `eligible-protected-scope-deploy`, `eligible-needs-human-japanese`,
  `eligible-needs-human-physical-device`, `eligible-recent-activity`) plus
  `eligible-stale-hold` and `eligible-blocked-without-reason` (eligible),
  `eligible-protected-word-only` (a title that merely contains the word),
  `eligible-hold-text-negation` (hold text is not matched),
  `eligible-older-row-without-activity`.
- `rank`: `rank-tiers-and-tie-break` (tiers 0-3, a closed parent, and a tier
  and timestamp tie that keeps input order), `rank-missing-activity` (Python's
  `datetime.min` fallback).

## Known shape differences

The port takes the request as JSON, so a few Python failure modes have no
message to compare with; they are covered by unit tests instead of fixtures.

- A ledger line that parses to something other than an object raises
  `AttributeError` in Python; the port returns
  `{"error": {"kind": "failed", "message": "ledger row is not a JSON object"}}`.
- A `parallel_work` that is truthy but not an object raises in Python; the port
  returns `failed` with `parallel_work is not an object`.
- A `now` or `_at` the port cannot read is `invalid_request`; in Python the
  request would fail later on the `None` it produced.
- `str()` of a list, a dict or a float is Python-shaped rather than
  byte-identical. It only reaches comparisons against the fixed words
  `ai`/`agent`/`multica`/`true`, open issue ids and ISO timestamps, which no
  container or float spelling can equal.
- `%Y` for a year under 1000 is zero-padded where the platform's `strftime`
  may not be; a ledger timestamp in that range is not a real ledger row.
- `\b` in the protected-title pattern is Python's word boundary
  (alphanumeric or `_`).
- A supplied line must not itself contain a line-break character: Python splits
  a file with `str.splitlines()`, which breaks on more than `\n`.
