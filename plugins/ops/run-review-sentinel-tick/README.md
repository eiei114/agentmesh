# Review sentinel work summary

This crate ports `review_work` and the reservation-receipt interpretation in
`worker_reserved` from the vault's `run-review-sentinel-tick.py`.

The sentinel tick runs the review recipe and then has to decide whether an
independent reviewer is needed at all. `review_work` answers that: it collects
the four review exceptions — `needs_review`, `needs_thread_review`,
`needs_no_action_review` and `dependencies.needs_review` — and drops every
empty category, so an empty result means the tick can reconcile without waking
the reviewer. `needs_review` is filtered first: a row whose source a native
worker already reserved is not handed to the reviewer a second time.

`worker_reserved` itself shells out to `work-queue-fanout.py`. This port keeps
that boundary: the caller supplies the delivery report and one synthetic
reservation receipt (the probe's exit code and its stdout text) per
`needs_review` row, in row order. A receipt reserves only when its exit code is
`0` and its stdout decodes to an object with `"ok": true` and
`"reserved": true`
— JSON booleans matched like Python's `is True`, so `1` and `"true"` do not
count. Stdout decoding follows `json_output`: the whole text as JSON, else the
last line that starts with `{` and parses. A failed, absent or unparsable probe
is not a reservation, so the row stays and the reviewer rechecks it live.
Suppression applies to `needs_review` only.

The port runs no subprocess, calls no Multica CLI, uses no git or network,
writes no gate state and triggers no Autopilot. Python remains the authority.

The stdio process reads one JSON object and writes one JSON response. Example:

```json
{
  "delivery": {
    "needs_review": [{ "issue": "SYN-R1" }, { "issue": "SYN-R2" }],
    "needs_thread_review": [{ "issue": "SYN-T1" }],
    "needs_no_action_review": [],
    "dependencies": { "needs_review": [] }
  },
  "reservations": [
    { "exit": 0, "stdout": "{\"ok\": true, \"reserved\": true}" },
    { "exit": 0, "stdout": "{\"ok\": true, \"reserved\": false}" }
  ]
}
```

```json
{
  "needs_review": [{ "issue": "SYN-R2" }],
  "needs_thread_review": [{ "issue": "SYN-T1" }]
}
```

```bash
cargo run -q -p agentmesh-ops-run-review-sentinel-tick < plugins/ops/run-review-sentinel-tick/testdata/reserved-rows-suppressed.input.json
```

Malformed requests exit 2 with `{"error": {"kind": "invalid_request"}}`: a
`delivery` that is not an object, a category that is a truthy non-list, a
`dependencies` value that is a truthy non-object, or a receipt without an
integer `exit` and a string `stdout`. Rows themselves are passed through as
given.
