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

Rust parity tests do not require Python or vault access. Every SHA, issue id, run
id, URL and account in the fixtures is synthetic.
