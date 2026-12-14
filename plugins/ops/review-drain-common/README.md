# Review drain hysteresis gate

Port of the vault's `review_drain_common.py` decision core. The binary reads one
JSON request and returns the gate exactly as the Python function does. Python
stays the authority: this crate is a library plus a stdio binary, it reads no
policy file, writes no state file, and never decides whether a controller may
execute work. An `active` result is a hysteresis decision, not an
authorization, and persistence stays with the caller's scheduled tick.

The binary reads one JSON request to EOF and emits one JSON result. `operation`
selects the function:

| `operation` | Request | Result |
| --- | --- | --- |
| `evaluate` | `count` (integer or null), `policy`, `state`, `now` | the gate object |
| `resolve_policy` | `policy` (or omitted) | the policy `load_policy` would return |
| `parse` | `value` | an ISO timestamp, or `null` when unusable |

`policy` is the already-loaded policy document; omitting it uses the Python
`DEFAULTS`, which keep the gate disabled. `resolve_policy` applies the same
`DEFAULTS` merge to a supplied payload and disables a malformed band
(`enter_at`/`exit_at` not integers with `0 <= exit_at < enter_at`) instead of
stopping execution. Unknown keys are dropped, as in `load_policy`.

`state` is the previously persisted gate. A truthy `active` field marks the
previous decision, and `entered_at`, `low` and `low_at` are carried forward
when the count is unknown or the band is still draining. Timestamps are
offset-bearing RFC 3339 with an explicit time zone; a naive, date-only or
otherwise unparsable stored timestamp is ignored, so the window restarts.
`now` must be an offset-bearing RFC 3339 timestamp too — the process reads no
host clock and no local time zone.

Reasons are `disabled`, `count_unknown_keep_previous`, `at_or_above_enter`,
`draining_to_exit`, `below_exit` and `below_enter`. `stalled` turns true once
`stall_alert_hours` have passed since the last new low; a new low resets it.

```bash
cargo run -q -p agentmesh-ops-review-drain-common < plugins/ops/review-drain-common/testdata/stall-at-threshold.input.json
```

Timestamps in the result use Python's `datetime.isoformat()` shape (microsecond
precision, `+00:00` rather than `Z`).
