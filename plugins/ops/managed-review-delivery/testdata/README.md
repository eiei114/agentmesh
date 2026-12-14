# Python parity fixtures

From the AgentMesh repository root, with `SCRIPTS_DIR` set to the local
`4_Project/Multica-Agent-Strategy/Scripts` directory that contains
`run-managed-review-delivery.py`, run (Git Bash):

```sh
python -B plugins/ops/managed-review-delivery/testdata/generate_expected.py "$SCRIPTS_DIR"
```

This imports the Python module and calls only the read-only helpers this crate
covers; it never runs the controller, `gh`, Multica or any write. The generator
writes every `*.input.json` request from its own case table and then writes each
`*.expected.json` from the Python answer for that request, including the
`pr_outside_owned_repo_allowlist` error document.

`delivery_guard_reason` imports `published-source-reconciliation` for two
registry/ledger answers. The generator replaces that module with a stub whose
answers come from the request's `published_receipt_guard`, which is the same
input flag the Rust port takes, so the real `delivery_guard_reason` body still
decides every branch.

Cases reuse the Python tests that cover the same helpers:
`Scripts/test-daily-delivery.py` (checks, PR decisions, the owner allowlist),
`Scripts/test-delivery-handoff.py` (repair revisions, the dispatch-stall
releases, the no-action admission) and
`Scripts/test-review-only-delivery.py` (the exact-head hold and the merge
guards).

The metadata byte-budget cases (`evict-*`, `fit-*`, `shrink-*`) call
`metadata_eviction_plan`, `fit_evidence_to_byte_budget` and
`shrink_review_evidence` directly and never `apply_metadata_with_eviction`. The
generator wraps their return values into the crate's plan shape without deciding
anything itself: `keep` is the existing keys the Python plan does not evict
(sorted, as `serde_json` renders a map), and `rewrite_evidence` is whether the
Python helper would have called `set_metadata` again (recorded by a stub, never a
real write). `fit-*` cases set `METADATA_BYTE_BUDGET` from `byte_budget` when a
case gives one. The named Python cases they reuse are
`Scripts/test-review-metadata-writeback.py`
(`test_native_8kb_rejection_halves_evidence_and_keeps_the_verdict`,
`test_no_room_for_meaningful_evidence_fails_closed`,
`test_small_evidence_is_written_unchanged`,
`test_large_map_trims_only_evidence_to_fit_native_8kb`,
`test_no_allowlisted_room_fails_before_any_write`) and
`Scripts/test-review-queue-dedupe.py`
(`test_advisory_context_yields_to_authoritative_verdict_at_the_key_limit`), with
the write each test observes replaced by the plan the crate returns.

Rust parity tests do not require Python or vault access. Every SHA, issue id, run
id, URL and account in the fixtures is synthetic.
