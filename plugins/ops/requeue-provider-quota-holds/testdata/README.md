# Python parity fixtures

Every `*.input.json` is one stdio request and `*.expected.json` is what the
vault module answered for it. The requests are synthetic: no real issue, run,
label, path or secret appears in them.

From the repository root, set `VAULT_SCRIPTS` to the vault script directory and
regenerate the expected JSON with Python (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/requeue-provider-quota-holds/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/requeue-provider-quota-holds.py"
cargo test -p agentmesh-ops-requeue-provider-quota-holds --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/requeue-provider-quota-holds/testdata/generate_expected.py "$env:VAULT_SCRIPTS/requeue-provider-quota-holds.py"
cargo test -p agentmesh-ops-requeue-provider-quota-holds --test parity
```

The generator imports the actual module and calls only `stamp`,
`latest_failure`, `requeue_reason`, `metadata_steps` and `metadata_command`. It
reads no issue, journal, policy or controller state; `now` comes from the
request. `cargo test` needs no Python and no vault checkout: `check_parity`
compares every pair, and the stdio tests assert one JSON document per request.

## Coverage

| Area | Cases |
| --- | --- |
| `stamp` | `Z`, a created-at fallback with a fraction, an offset, a naive value, an unparsable value |
| `latest_failure` | active run rejected and allowed, unstamped terminal run, non-infra latest, `429`, `error` status, a cancelled latest run, a missing id |
| `requeue_reason` | every early return, the `402`-style fragment, the whole-word code boundary, the three-run lane hold and its expired window |
| `metadata_steps` | delete-then-set order, an existing `previous_blocked_reason`, the byte budget, the 50-key budget, exactly 50 keys |
| `metadata_command` | set and delete |

Only one flag case appears per reason: the eleven `protected:` flags are
covered by the crate's `protected_fires_for_every_flag` test, which iterates the
list the crate actually uses.

## Request boundary

Each run and task carries `infra_failure`, the caller's lane-health
classification of that run's `error` string. The generator asserts every flag
equals what `lane_health.INFRA` answers, so a fixture cannot disagree with the
oracle.

`stamp` reads the offset-bearing RFC 3339 wire format Multica writes. Python's
`datetime.fromisoformat` also accepts compact (`20261201T034727Z`), week-date,
and space-separated spellings; those answer `null` here instead of a stamp.
Every spelling Python reads as naive also answers `null`, exactly as Python's
`stamp` drops it, and fines below a microsecond are truncated as Python
truncates them.

A rejection is a decision: `latest_failure` and `metadata_steps` answer
`{"error": {"kind": "failed", "message": "<python reason>"}}`, which the kit
writes with exit code 1. Request shapes Python would raise `KeyError` or
`AttributeError` on (a missing `issue.metadata.blocked_reason`, a non-object
`issue.metadata`, a `failed` run without an id or an offset-bearing stamp, a
`now` without an offset) are answered as `invalid_request` instead.
