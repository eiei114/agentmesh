# Python parity fixtures

The inputs are synthetic and include cases adapted from the vault's
`test_review_handoff_compaction.py`. From the repository root, set
`VAULT_SCRIPTS` to the vault's `4_Project/Multica-Agent-Strategy/Scripts`
directory, then run these commands (Bash):

```bash
testdata=plugins/ops/harvest-review-handoff/testdata
python "$testdata/generate_expected.py" "$VAULT_SCRIPTS/harvest-review-handoff.py"
cargo test -p agentmesh-ops-harvest-review-handoff
```

The generator imports the actual Python module and calls
`handoff_cooldown_hours` or `should_skip_handoff_check` for each input. It
does not invoke the Python entry point or access a live issue or PR. Rust
compares the library results with `check_parity` and separately exercises
the same inputs over stdio.

## Request boundary

Set `operation` to one of the two function names and pass an `issue` object
with its metadata. For `should_skip_handoff_check`, also supply `now` as an
offset-bearing RFC 3339 timestamp and optionally `current_pr_head_sha`
(string or `null`). Omitting the head or passing `null` uses the metadata
PR head; an explicit empty string does not. The timestamp fields use the
controller's offset-bearing RFC 3339 wire format, not the full range of
Python `fromisoformat` inputs; no machine-local time zone or clock is read.
Timestamps in the result are formatted in JST at Python's microsecond
precision. An unusable `review_handoff_checked_at` yields `null`, not a
request error.
