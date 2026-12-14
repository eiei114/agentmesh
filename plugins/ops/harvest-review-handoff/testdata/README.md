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

The generator imports the actual Python module and calls the module function
named by each input's `operation` (`handoff_cooldown_hours`,
`should_skip_handoff_check`, `has_pr_binding`, `is_pr_bound_candidate`,
`metadata_handoff_is_current`, `repair_fingerprint`,
`compact_primary_handoff`). For `assess_handoff` it calls the module's
`assess_handoff` and mirrors only the evidence branching that `discover`
performs around it (uninspected PR, missing head, PR body appended to the
description); `fetch_pr_handoff_evidence` is replaced by the request's
`evidence` object, so no `gh` call is made. It
does not invoke the Python entry point or access a live issue or PR. Rust
compares the library results with `check_parity` and separately exercises
the same inputs over stdio.

## Request boundary

Set `operation` to one of the function names above and pass an `issue` object
with its metadata. For `should_skip_handoff_check`, also supply `now` as an
offset-bearing RFC 3339 timestamp and optionally `current_pr_head_sha`
(string or `null`). Omitting the head or passing `null` uses the metadata
PR head; an explicit empty string does not. The timestamp fields use the
controller's offset-bearing RFC 3339 wire format, not the full range of
Python `fromisoformat` inputs; no machine-local time zone or clock is read.
Timestamps in the result are formatted in JST at Python's microsecond
precision. An unusable `review_handoff_checked_at` yields `null`, not a
request error.

## Added operations

- `has_pr_binding`: `issue` only.
- `is_pr_bound_candidate`: `issue`, `now`, integer `completed_within_hours`.
- `metadata_handoff_is_current`: `issue`, optional `current_sha`; null,
  omitted or empty falls back to the issue's own `pr_head_sha`, as in Python.
- `repair_fingerprint`: `issue_id`, `pr_head_sha`, `repair_reason`; the result
  is SHA-256 hex of the exact string `<issue_id>|<pr_head_sha>|<repair_reason>`.
- `assess_handoff`: `issue` and `evidence` (`body`, `head_ref_oid`,
  `inspected`, `unavailable_reason`). Result `outcome` is `assessed` (with
  `assessment`) or `skipped` (with `warning` and `skipped`); an uninspected PR
  is never turned into a pass or a failure.
- `compact_primary_handoff`: `repair_candidates`, `clean_handoffs`.

`review_handoff_checked_at` and `review_handoff_no_action_until` in an
assessment's `metadata_writeback` stay `null`: `discover` fills them from its
clock and the write path is not ported.

## Fixture commands

Every `*.expected.json` was produced by the single command above
(`python generate_expected.py "$VAULT_SCRIPTS/harvest-review-handoff.py"`),
which rewrites all of them from the matching `*.input.json`. The new fixtures
are the `current-*`, `fingerprint-*`, `binding-*`, `candidate-*`, `assess-*`
and `compact-*` files; `fingerprint-delimiter-joined` pins the
delimiter-joined SHA-256.
