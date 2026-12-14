# Review work-summary parity fixtures

Each input file holds the already-collected review delivery report
(`delivery`) and one synthetic reservation receipt per `needs_review` row, in
row order. A receipt is the probe's exit code (`exit`) and its captured stdout
(`stdout`). The expected document is the exact dict `review_work` returns, with
the sentinel's own `worker_reserved` bound to those receipts.

The generator replaces `run_step` with the receipt provider and points the
synthetic root at a path that never leaves the process. It never runs
`work-queue-fanout.py`, a vault helper, the Multica CLI, git, an Autopilot
trigger or a file write outside `testdata/`, and `review_work` saves no gate
state here. Fixture IDs and PR names are synthetic; they carry no real issue
IDs, PR URLs, paths, credentials or artifacts.

From the repository root, set `VAULT_ROOT` to the notes checkout and run:

```sh
python -B plugins/ops/run-review-sentinel-tick/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-run-review-sentinel-tick --test parity
```

Covered cases:

- `empty-delivery` — every queue empty: Python drops each empty category, so
  the result is `{}` and the tick takes the reconciliation path.
- `reserved-rows-suppressed` — suppression is scoped to `needs_review` only,
  while `needs_thread_review`, `needs_no_action_review` and
  `dependencies.needs_review` pass through unchanged and keep their order.
  The receipts cover an exact `true` reservation, an exact `false`, a
  non-zero exit with `reserved: true`, stdout with a log line before the JSON
  object, and `"reserved": "true"` as a string: only the exact boolean pair
  suppresses a row, and the other three survive a probe that failed, was
  noisy, or answered with a non-boolean.
- `thread-and-no-action-only` — the two review queues without a reservation
  check, a truthy-but-falsey `dependencies` list, merged/closed counts and
  `verified_today` present in the report but absent from the result.
- `unresolved-probes-and-dependency-queue` — an empty stdout and a non-exact
  `ok` string leave both `needs_review` rows un-suppressed, and the
  `dependencies.needs_review` queue still appears next to a dependency probe
  error.

A receipt list shorter than the `needs_review` queue is covered by the
library's unit tests rather than a fixture: Python always probes every row,
so its output for such a request cannot be captured. The port keeps those
rows, the same answer an unknown probe gives.
