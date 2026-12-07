# Python parity fixtures

From the AgentMesh repository root, run the exact generation command (Git Bash):

```sh
python plugins/ops/free-model-slot/testdata/generate.py "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/free_model_slot.py"
```

If the source checkout is elsewhere, substitute its `free_model_slot.py` path.
The generator builds synthetic JSON requests, decodes the exact input with
Python's `json.loads`, and executes the original Python function definitions
(`zero_cost`, `passing`, `ranking_key`, `winners`, `free_runtime_id`,
`free_profile`, `assignment`, `active_exhausted`) plus the module constants they
read (`SPREAD`, `EXHAUSTION_TTL`, `FREE_RUNTIME`, `MAC_IOS_FREE_RUNTIME`) to
produce the paired results. It imports `lane_health.py` from the same directory
for the real `lane_health.parse` that `active_exhausted` calls. It does not
import the controller or read any snapshot, registry, or runtime state.

Costs and legacy gates adapt cases from `test-free-model-slot.py`. External
cases cover both exact gate sets, missing, extra and false gates, numeric
equality with `True`, and ignoring evaluations. Winner snapshots cover rejected
rows, quality/completions/context/model ordering, stable exact ties, defaults,
and historical score alongside V2 rows.

## Assignment and exhaustion cases

Each case below reuses a named case of `test-free-model-slot.py`; the Python
test itself passes against the same module slice.

| Fixture | Python test |
| --- | --- |
| `assignment-spread-and-core`, `assignment-spread-cap` | `test_assignment_spread_and_core` |
| `assignment-ios-free-runtime`, `assignment-ios-restores-luna` | `test_ios_assignment_and_luna_fallback_never_leave_mac` |
| `assignment-luna-pinned` | `test_luna_pinned_tier_never_moves_to_free_model` |
| `assignment-no-winner-restores-luna` | `test_no_winner_restores_exact_luna` |
| `active-exhausted-mixed`, `active-exhausted-boundary-ttl` | `test_exhausted_model_is_avoided_and_expires_after_ttl` |
| `assignment-exhaustion-moves-whole-model` | `test_model_exhaustion_moves_every_agent_on_that_model_at_once` |

`assignment-spread-cap` adds eleven agents and ten passing models so the
`SPREAD` truncation is visible; a Rust unit test also pins `SPREAD == 8`.
`assignment-exhaustion-moves-whole-model` carries the exclude list
`active_exhausted` answers for a one-hour-old stamp, because the crate ports
that shared exclusion and the assignment, not `health_plan`, which builds the
rest of the plan.

`assignment-exclude-model`, `assignment-excluded-all-restores-luna`,
`assignment-empty-slot`, `free-runtime-id-*`, `free-profile-*` and
`active-exhausted-missing-state`, `-null-state`, `-empty-models` cover the
remaining branches of the ported functions.

## Timestamp boundary

`active_exhausted` compares each stamp with the request's aware `now`, exactly
as the controller does, so a stamp one TTL old has expired (`<`, not `<=`) and a
future stamp is still active. The port reads the offset-bearing RFC 3339
spelling the controller writes with `datetime.isoformat()`; a naive spelling
would make Python's subtraction raise `TypeError`, so the port answers an
`invalid_request` for it instead of silently dropping the model.
`active-exhausted-mixed` keeps the `+09:00` stamp so the offset arithmetic is
covered, and drops only stamps Python's `lane_health.parse` also rejects.

The parity test also passes the raw inputs for the adjacent-float cases through
the built stdio binary: `0.9999999999999999` must not satisfy a v1 or v2 gate,
and quality `1.0` must rank ahead of it even when model IDs sort the other way.

```sh
cargo test -p agentmesh-ops-free-model-slot --test parity
```
