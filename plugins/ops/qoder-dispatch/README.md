# Qoder dispatch

This crate ports the pure decision core of `qoder-dispatch.py`: which
unassigned `todo` source goes to the Qoder Cloud peak or off-peak agent, how
many Qoder runs are busy against the price-window cap, and what to do with
sources already on Qoder (wait, return the completed run's `QODER_RESULT`,
time out an active run, or fall back to the lead). Python remains authoritative
until a separate owner decision switches the workflow.

Ported: `ACTIVE`, `FAILED`, `SETTLED`, `rows`, `unwrap`, `parse_time`,
`off_peak`, `qoder_runs`, `qoder_result`, `paid_pools_walled` and `plan`.

Not ported, and absent from the crate: `apply` (the `issue metadata set`,
`issue assign`, `issue cancel-task` and `issue status` calls), `main` (argparse,
config read, the OS clock, the state lock and directory, the
`qoder-dispatch/ticks-<YYYY-MM>.jsonl` ledger and the `pool-balancer/state.json`
read), `CONFIG_PATH`, `STATE_DIR` and the `Api`/`multica_api` wiring. The
library and binary make no file, clock, process, network or Multica call and
expose no mutation. The distinct `qoder-patch` crate is unrelated.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `plan` | `config`, `now`, `paid_walled`, `workflow_response`, `todo_response`, `assignee_responses` (object keyed by agent id), `runs_by_source` (object keyed by source id), `messages_by_run` (object keyed by run id) | the Python `plan` dict: `window`, `agent_id`, `cap`, `busy`, `paid_walled`, `actions` |
| `off_peak` | `now`, `window` (`[start, end]`) | boolean |
| `qoder_runs` | `runs_response`, `agents` (array of ids) | the agents' runs, newest `created_at` first |
| `qoder_result` | `messages_response` | the result word, or `"missing"` |
| `paid_pools_walled` | `state_text` (string, or `null` when unreadable) | boolean |

`config` needs `workflow_id`, `peak_agent_id`, `offpeak_utc` (two integers),
`cap_peak`, `cap_offpeak` and `child_timeout_minutes`; `offpeak_agent_id` and
`cap_paid_walled` are optional. Config field names and result keys match the
Python dicts, so a shadow comparison is a plain JSON comparison. `now` is an
ISO-8601 timestamp with a UTC offset. A request that is not an object, an
unknown `op`, a missing or mistyped field or an invalid config type returns
`{"error": {"kind": "invalid_request", "message": ...}}`. Missing response keys
and `null` responses are empty responses, never a panic.

Actions carry `source` (the identifier), `source_id` and `action`, plus only the
keys Python adds: `wait_capacity` (`busy`, `cap`), `dispatch` (`agent_id`,
`window`), `fallback` (`reason`, and `cancel_run` for `qoder_timeout`, or
`error` and `run_id` for a failed run), `return` (`result`, `run_id`);
`skip_assigned` and `wait_qoder` have no extra keys.

## Behaviour pinned by fixtures

- Price window: `start <= hour < end`, or `hour >= start or hour < end` when the
  window wraps midnight. The hour is the hour in `now`'s own offset, like
  Python's `datetime.hour`.
- Cap: off-peak cap in the window, else the peak cap; while `paid_walled`, the
  larger of that cap and `int(cap_paid_walled or cap)`. An unreadable, malformed
  or non-object balancer state, a missing, non-object or falsy `walls`, or
  `go` missing, falsy or `"ok"` is not walled.
- Sources are the `todo` rows plus the rows still on a Qoder agent (agents in
  ascending id order, settled statuses and a truthy `metadata.qoder_outcome`
  excluded), merged by `id` with the first position and the last data.
- Run lifecycle, timeout strictly greater than `child_timeout_minutes`,
  `started_at or created_at`, `qoder_dispatched_at` before `updated_at`, and
  errors cut to 300 code points.

## Differences recorded

- Timestamps: the crate reads timezone-aware, extended-format ISO-8601
  (`YYYY-MM-DD`, `T` or a space, `HH:MM[:SS[.f]]`, then `Z`, `+HH`, `+HH:MM`,
  `+HHMM` or `+HH:MM:SS`), which is what the Multica API and
  `datetime.isoformat()` write. Everything else is unreadable (`null`). That
  includes naive timestamps, for which Python raises on the subtraction, and
  shapes Python 3.14 also accepts but the API never writes: basic format,
  date-only, `T24:00`, hour-only times, and a space before the offset.
- A non-string timestamp is unreadable, like Python's `str(value)` text that is
  not a timestamp.
- Rows that are not objects (`null`, numbers, strings) are skipped; Python
  raises on them. A source needs a string `id` and an `identifier`, a used run
  needs an `id`, and an array or object where Python would print a `repr` (a
  run `error`, a message `content`, a `created_at`) is `invalid_request`.
- A truthy non-object `walls` is not walled. Python raises an uncaught
  `AttributeError` there; the issue specifies the fail-closed value.
- `paid_pools_walled` parses with `serde_json`, which rejects the `NaN` and
  `Infinity` tokens that Python's `json.loads` accepts; such a state is read as
  malformed (not walled).
- The result marker `QODER_RESULT\**\s*:\s*`?([a-z_]+)` is matched by hand, so
  the crate adds no regex dependency. `\s` follows Python (`char::is_whitespace`
  plus `\x1c`-`\x1f`). A 1,500-case randomized comparison against Python (not
  committed) agreed with the crate for result extraction and for supported
  timestamp shapes.
