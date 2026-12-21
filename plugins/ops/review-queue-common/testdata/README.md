# Python parity fixtures

From the agentmesh repository root, with `VAULT_ROOT` set to the vault checkout
root, run this command in Bash:

```bash
python plugins/ops/review-queue-common/testdata/regenerate.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/review-queue-common.py"
```

The generator extracts and executes the original definitions from
`review-queue-common.py` (`next_action`, `queue_summary`, `queue_row`,
`input_fingerprint`, `rejection_dedupe`, `estimate_scan_requests`,
`decayed_usage`, `last_scan_age_hours`, `record_scan_usage`, `ordered_queue`) and
the pure helpers `parse_dt`, `metadata` and `parse_metadata_value` from the
neighbouring `autopilot_common.py`, without importing or running any of the
Python controller code. The clock is always the request's `now`. Every input is
synthetic. The scan-budget cases are named after the Python tests in
`test-review-queue-dedupe.py` they reuse: `fingerprint-*` (input digest ignores
approval bookkeeping and check order, and what reopens review), `dedupe-*` (the
six-hour quiet window and the future/invalid/forged-context rule), `estimate-*`
(`test_in_scope_scan_budget_pass_is_deterministic`), `decay-*`
(`test_scan_usage_decays_and_shrinks_before_the_retry`,
`test_scan_budget_ledger_is_bounded_input`), `record-*` (including
`record-deferred-source-is-not-charged`), `order-*` (the rescan rotation, the
deferred-source charging rule and the queue order) and `queue-row-*`. Decay
cases use whole multiples of the 6-hour half-life so results are exact. The
original four summary cases cover all coverage
labels, mixed and entirely unknown ages, repeated reasons and groups, first
appearance order, and action precedence when deferral and child rules overlap.

```bash
cargo test -p agentmesh-ops-review-queue-common --test parity
```
