# Qoder dispatch parity fixtures

The expected files are generated from the vault's `qoder-dispatch.py`. Each
`<name>.input.json` is a stdio request with an `op` field (`plan`, `off_peak`,
`qoder_runs`, `qoder_result` or `paid_pools_walled`); the generator calls the
matching Python function directly and writes `<name>.expected.json`. It never
runs `multica`, the module's `apply` or `main`, reads no vault config and
touches no pool-balancer state: the module's `api` callable is a small fake
built from the synthetic request (see the generator's docstring).

From the repository root:

```sh
python plugins/ops/qoder-dispatch/testdata/generate_expected.py
```

The generator imports `qoder-dispatch.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. It needs no other vault
files.

The input files are hand-authored and committed; only the expected files are
regenerated. Every input is synthetic: no real issue id, agent id, vault path
or secret appears in them. `WindowTests` and the pure `PlanTests` of
`test-qoder-dispatch.py` are reused; the two `ApplyTests` are not, because
`apply` is a live Multica mutation and stays in Python.

The one expectation that is not Python's raw output: for `paid_pools_walled`
with a truthy non-object `walls` (`wall-walls-*-fails-closed`), Python raises an
uncaught `AttributeError`, and the generator records `false`, the fail-closed
value the port is specified to return. Inputs that make Python raise otherwise
(naive timestamps, `null` rows) are not fixtures; `tests/parity.rs` checks the
crate's behaviour for them directly.

## Coverage

- `window-*`: `off_peak` boundaries for `[14, 24]` and the wrapping `[22, 6]`,
  `start == end`, `Z`, offset and fractional `now`, the local hour of a
  non-UTC `now`, and the accepted timestamp spellings.
- `plan-*` (existing cases): off-peak and peak caps and agents, paid-wall cap,
  off-peak fallback to the peak agent, busy sources against the cap, completed
  return and failed fallback, running timeout, assigned requeue, lead runs
  filtered out, in-review completed source returned while an already-outcome
  source is ignored, other projects and reviewer steps ignored.
- `plan-todo-*`, `plan-workflow-*`, `plan-assignee-*`, `plan-runs-*`: wrapped
  `{"issues"}` / `{"items"}`, bare-list and `null` responses, a present `null`
  key that does not fall back to `items`, and workflows without projects.
- `plan-active-*`, `plan-failed-*`, `plan-other-status-*`: every `ACTIVE` and
  `FAILED` spelling (waiting and timing out), unknown statuses, and the exact
  timeout boundary down to the microsecond, including float and zero timeouts.
- `plan-started-at-*`, `plan-never-started-*`: `started_at` falling back to
  `created_at`, empty and invalid values, offsets, fractions and future
  starts; `qoder_dispatched_at` over `updated_at`, invalid or empty metadata
  timestamps, and no timestamp waiting.
- `plan-error-*`: errors of 300, 301 and 400 characters, multibyte and emoji
  errors, and missing, null and non-string errors.
- `plan-duplicate-*`, `plan-*-order-*`, `plan-busy-*`: duplicate source ids
  replacing data while keeping the first position, sorted Qoder agent order and
  busy counting.
- `plan-outcome-*`, `plan-settled-*`, `plan-unsettled-*`,
  `plan-*-project-*`: falsy and truthy `qoder_outcome`, null metadata, every
  settled status, and other-project filtering.
- `plan-cap-*`: missing, `null`, zero, lower, equal, larger, float and negative
  `cap_paid_walled`, and zero or negative caps.
- `result-*`: missing and `null` messages, bold and backticked markers,
  non-text messages, several messages and `seq` ordering, missing and equal
  `seq`, whitespace variants, a word that stops at a non-`[a-z_]` character,
  case sensitivity and no marker.
- `runs-*`: agent filtering, wrapping, equal and missing `created_at`, string
  ordering and stability.
- `wall-*`: missing, malformed and non-object state, `walls` `null` and
  non-object, `go` absent, `"ok"`, falsy and other, and `opendesign` values.
