# Provider-quota requeue decisions

This crate ports the decision core of the vault's
`requeue-provider-quota-holds.py`. Python stays the authority for the ten-minute
work-queue tick; this crate only answers what that controller would decide,
without touching anything:

- no `multica` CLI call, no issue mutation, no status or label change;
- no journal, policy or state file read or written;
- no clock: `now` is a request field;
- no run is started, not even in shadow.

`metadata_command` builds the command vector the controller would run, and
`metadata_steps` builds the transaction it would write. Neither executes it.

## Request

One JSON object. Extra keys are ignored.

| `operation` | Fields | Result |
| --- | --- | --- |
| `stamp` | `run` (object) | aware timestamp as Python `isoformat`, else `null` |
| `latest_failure` | `runs` (array of objects), `allow_active` (bool, default false) | the latest terminal run object, or a rejection |
| `requeue_reason` | `issue` (object), `failed` (run object), `tasks` (array), `now` (offset-bearing RFC 3339) | a reason string, or `null` when the requeue may proceed |
| `metadata_steps` | `issue` (object), `failed` (run object) | the planned steps, or `metadata_capacity` |
| `metadata_command` | `ref` (string), `step` (object) | the command vector |

A rejection is a decision, not a transport error: it is answered with
`{"error": {"kind": "failed", "message": "<python reason>"}}` and the kit's
exit code 1. A request that does not match the shape above is
`invalid_request` with exit code 2.

### `infra_failure`

`latest_failure` and `requeue_reason` need lane health's classification of a
run's `error` string, which Python reads with `lane_health.INFRA`. The caller
classifies and supplies the answer as each run's `infra_failure` boolean, so
this crate imports neither `lane_health` nor any other port crate. The parity
fixtures assert that every supplied flag equals what the Python pattern answers
for the same `error` text.

`requeue_reason` keeps the module's own `REASON_INFRA` fragment check on
`blocked_reason` (`402`/`429`/`503` as whole words, `insufficient[_ ]balance`,
`quota`, `coding[_ ]plan`, case-insensitive) because that constant belongs to
this module, not to lane health.

## Decisions

`latest_failure` follows Python exactly: an active run rejects with
`active_run` unless `allow_active`; a terminal run without a usable stamp
rejects with `terminal_run_unknown`; the latest terminal run must be `failed`
or `error`, carry an id, and be an infrastructure failure, else
`latest_run_not_infra_failure`. Python's `max` keeps the first of equal stamps,
and so does this port.

`requeue_reason` returns the first matching reason in Python's order:
`in_review_label_only` (any status other than `blocked`), `human_owned`
(`assignee_type == "member"` or `work_owner == "human"`), `protected:<flag>`
for the first protected flag whose metadata value reads as `true`
(case-insensitively, so a JSON `true` counts), `blocked_reason_not_infra`,
`assignee_lane_held` (the newest three terminal runs inside three hours all
failed/error with `infra_failure`), and `no_newer_completed_agent_run` (no
`completed` task stamped after the failed run).

The lane hold is the one decision that comes from `lane_health`: the controller
calls `lane_health.infra_failure(tasks, now)` inside `requeue_reason`. This
port keeps the window and streak (three newest terminal runs inside three
hours, all `failed`/`error`) because that is the gate the requeue asks about,
and takes lane health's error classification as the supplied `infra_failure`
flag rather than importing the pattern.

`metadata_steps` emits every delete before any set, then re-checks the capacity
after each step: more than 50 keys, or a compact UTF-8 encoding above
`8192 - 256` bytes, rejects with `metadata_capacity`. A set is skipped when the
metadata already holds Python-equal value (`1 == True`, `1.0 == 1`), matching
the controller's `!=` guard.

## Protected flags

`agentmesh-ops-blocked-protection` keeps its `FLAGS` list private on
`origin/main`, so this crate defines the same eleven flags in the same order
and `protected_fires_for_every_flag` iterates its own list.
