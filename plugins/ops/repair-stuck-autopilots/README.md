# repair-stuck-autopilots

Pure decision core of the vault's `repair-stuck-autopilots.py`: which active
autopilots are stuck, whether the streak is externally caused, which stuck
autopilot gets a bounded repair job, and the exact job body. Python stays the
authority; this crate is for shadow comparison before any cutover.

The crate reads nothing and writes nothing: no filesystem, clock, process,
network, state file or Multica call, and no mutation operation. The request
carries the explicit `now` and everything Python loaded (API responses,
inventory issues, attempts, project/workflow responses, ordered lane slots).

Left in Python: `AutopilotRepair.__init__`, `autopilots()`, `runs()` and every
Multica CLI call, `create_job()`, `run()` (state lock, state file, `THROTTLE`,
error wrapping, `apply`), `load_flow_repair`, `flow.inventory()`,
`flow.lane_slots()` and `main()`.

## Stdio ops

One JSON request on stdin (`op` plus the fields below), one JSON result on
stdout, in the shape of `docs/python-migration-v0.md`. Result values carry
Python's names, so a shadow comparison is a plain JSON comparison.

| `op` | request fields | result |
| --- | --- | --- |
| `run_outcome` | `run` | `"stuck"` or `"ok"` |
| `external_failure_class` | `failure_reason` | `"provider_quota"`, `"daemon_interrupted"` or `null` |
| `stuck_evidence` | `runs`, optional `needed` (default 2) | the newest `needed` runs unchanged, or `null` |
| `open_jobs` | `issues` | open repair jobs keyed by `str(source_autopilot_id)` |
| `native_todo_handler` | `project_response`, `workflow_response` | the Todo handler agent id, or `null` |
| `job_body` | `autopilot`, `evidence` (runs plus `result_text`) | the job description |
| `plan_repair` | `autopilots_response`, `runs_by_autopilot`, `issues`, `attempts`, `now`, `project_response`, `workflow_response`, `lane_slots` | `{ok, apply: false, stuck, dispatched, skipped, errors}` |

* `job_body` takes `result_text`, Python's
  `json.dumps(run.get("result") or {}, ensure_ascii=False)`, because serde_json
  cannot keep object key order or every float spelling. The last 1200 code
  points are rendered.
* `lane_slots` is an ordered array of `{"lane": "<agent_id>", "slots": <int>}`
  with unique lane names; the first lane wins a tie. A native Todo handler
  replaces it with one lane holding `MAX_NEW` slots.
* `plan_repair` is the dry run: dispatch rows have no `job`, the slot count is
  decremented, and `attempts` is never changed. The native handler is resolved
  only when a candidate exists, so an invalid project lead errors only then.
* `now` and attempt timestamps must be aware ISO-8601 (`Z` or an offset).
  A naive or unreadable `created_at` reads as no cooldown.
* `BRIEF` is a `pathlib.Path` in Python, so `job_body()` renders it with the
  platform separator. The crate emits the Windows spelling the vault runs with
  (`BRIEF_RENDERED`).
* A non-object request, unknown op, missing or mistyped field, or malformed
  container is `invalid_request`. `native_todo_lead_not_agent`,
  `native_todo_handler_identity_unknown` and Python's `int()` errors for a bad
  attempts `count` are `failed` with Python's message.

See [fixture regeneration](testdata/README.md).
