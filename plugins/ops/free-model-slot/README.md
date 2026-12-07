# Free-model ranking and assignment plan

This crate ports the read-only functions of `free_model_slot.py`: the four
snapshot-ranking helpers `zero_cost`, `passing`, `ranking_key` and `winners`,
the pure profile helpers `free_runtime_id` and `free_profile`, the weekly
`assignment` plan and the shared `active_exhausted` exhaustion TTL. It does not
fetch model data, apply an assignment, compute health plans, or write state.
Python remains the controller authority.

The stdio binary reads one JSON document to EOF and writes one JSON result.
For example, `{"op":"zero_cost","meta":{"cost":{"input":0,"output":0}}}`
returns `true`.

| `op` | Request field | Result |
| --- | --- | --- |
| `zero_cost` | `meta` object | Boolean |
| `passing` | `row` object | Boolean |
| `ranking_key` | `row` object | Three negated metrics and a model ID, as a JSON array |
| `winners` | `models` array of rows | Full passing rows in stable rank order |
| `free_runtime_id` | `agent` object, optional | Runtime ID for the agent's constraint |
| `free_profile` | `model` string, `agent` object optional | Free lane profile object |
| `assignment` | `slot` object, `ranking` object, `exclude` array optional | One plan row per slot agent |
| `active_exhausted` | `state` object, `now` string | Models still inside the TTL, as written |

V2 uses benchmark quality, completed runs, uncapped context and model ID.
V1 and legacy snapshots keep score order with model ID as the tie-break. The
same tuple comparison applies in a mixed snapshot; there is no separate
version priority. A failing row need not have a score or model ID.

## Assignment

`assignment` is a plan, never an apply: it returns the per-agent `target` and
`reason` and never calls `pi` or the Multica CLI. It round-robins over the top
`SPREAD` passing models, which is `8` in the module and in `SPREAD` here. Core
agents are ordered first, so they take ranks 1, 2, ...; a stable sort keeps slot
order inside each group. A `luna_pinned` agent keeps its exact `luna_fallback`
with reason `luna_pinned_review_gate` and consumes no rank. An agent the
round-robin did not reach also keeps its fallback, with reason `weekly_rank`, or
`no_passing_model_restore_luna` when nothing passes. `free_profile` answers the
target for an unconstrained agent (`FREE_RUNTIME`) and for a `mac-mini-ios`
agent (`MAC_IOS_FREE_RUNTIME`), which never leaves the Mac.

`active_exhausted` is the 24-hour `EXHAUSTION_TTL` both weekly selection and
runtime health read. It returns only models whose stamp is readable and younger
than the TTL, exactly as the state document wrote it; a future stamp is still
active. Stamps use the controller's offset-bearing RFC 3339 format.

Parity applies to JSON ranking snapshots and JSON plan documents, not arbitrary
Python objects or Python exceptions. The stdio handler reports invalid request
shapes through the ops kit. Numeric input is bounded by `serde_json`'s default
number representation; the `ranking_key` JSON result uses a double if a negated
integer cannot be represented as a native JSON integer. Sorting still compares
native integer inputs without rounding them to doubles.
