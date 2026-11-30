# Python parity fixtures

The requests are synthetic and cover `HysteresisTests` from the vault's
`test_review_drain_mode.py`, plus the request boundary: unknown and float
counts, the enter and exit boundaries, drain-keeping, the stall window, stored
timestamps that `_parse` rejects, and the `DEFAULTS`/band handling of
`load_policy`. No issue, PR, state file, policy file or controller is read.

From the repository root, set `VAULT_SCRIPTS` to the vault script directory and
regenerate the expected JSON with Python (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/review-drain-common/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/review_drain_common.py"
cargo test -p agentmesh-ops-review-drain-common --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/review-drain-common/testdata/generate_expected.py "$env:VAULT_SCRIPTS/review_drain_common.py"
cargo test -p agentmesh-ops-review-drain-common --test parity
```

The generator imports the actual module and calls only `evaluate`, `_parse` and
`load_policy`'s `DEFAULTS` merge, with the file read replaced by the supplied
payload. `cargo test` needs no Python and no vault checkout: `check_parity`
compares every pair, and the stdio test asserts one JSON document per request.

## Request boundary

`now` and stored state timestamps are the controller's offset-bearing RFC 3339
wire format, not the full range of Python `fromisoformat`. A timestamp without
an offset, a date-only value and the compact `YYYYMMDDT...` form are treated as
unusable (`null` for `parse`, ignored for state). Python's 6-digit
microsecond precision applies, and `_parse` truncates finer input.

Python treats `bool` as `int`, so a boolean `count` is a known count. A float
count is not an `int` and therefore keeps the previous decision, exactly as
`isinstance(count, int)` does. A `null` or absent `count` does the same.
