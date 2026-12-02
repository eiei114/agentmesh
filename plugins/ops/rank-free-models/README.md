# Free-model ranking score, gates and summary

Port of the deterministic ranking core of the vault's `rank-free-models.py`.
Python stays the controller authority: this crate is a library plus a stdio
binary that fetches no catalog, discovers no OpenCode models, reads no Multica
history or health file, runs no model, assigns no agent and writes no state.
Every value those steps produce is supplied in the request.

```text
score(row)                    the diagnostic /100 composite
evaluate(model, meta, ...)    the availability gate dict for one catalog entry
task_models(task)             the provider/model names a task row reports
render_summary(data)          the weekly Markdown table
```

The binary reads one JSON request to EOF and emits one JSON result.
`operation` selects the ported function:

| `operation` | Request | Result |
| --- | --- | --- |
| `score` | `row` | the composite as a number |
| `evaluate` | `model`, `meta`, `available`, `zero_cost`, `exhausted` | the ranking row |
| `task_models` | `task` | the model names, sorted |
| `render_summary` | `data` | the Markdown document |

```bash
cargo run -q -p agentmesh-ops-rank-free-models \
  < plugins/ops/rank-free-models/testdata/score-no-real-runs.input.json
```

## `score`

`70 * benchmark.quality + 20 * real_rate + 6 * context/200000 + 4 * output/32000`
with the `.5` neutral prior when the model has no real runs, rounded to three
decimals the way Python's `round(value, 3)` rounds (the exact binary value,
ties to even). `real_rate` counts `real_runs.completed` against
`completed + failed_non_infra`, so infra failures neither help nor hurt, and a
missing benchmark quality uses the `.25` prior. Context is capped at 200K and
max output at 32K; a negative limit counts as zero.

## `evaluate`

The `free` / `available` / `not_deprecated` / `tool_metadata` /
`not_exhausted` gate dict, `ranking_method="external-benchmarks-v2"` and the
`availability_evidence` string. The zero-cost classification of the catalog
entry is the `zero_cost` request flag: the slice does not import
`free_model_slot.zero_cost`, so the caller keeps the one definition of a free
entry.

## `task_models`

`provider/model` for every `usage` entry, `provider` defaulting to `opencode`,
plus the trailing `model` and `model_id` fields. Python returns a set; the
result is that set sorted, because a set has no JSON form.

## `render_summary`

The table, the vendor-versus-percentile cells, the `passing()` rank/gate
column, the sources and signal-error sections, and the assignment and
fixed-lane plan sections. The rendered order is taken from the snapshot, except
for three orders Python only keeps through dictionary insertion:

- metrics follow `WEIGHTS` (`epoch_mirrorcode`, `epoch_swe_verified`,
  `aider_polyglot`, `arena_agent`, `arena_webdev`, `epoch_gpqa`,
  `vendor_deepswe`, `vendor_swe_verified`, `hf_lightning_swe`);
- sources follow `collect_sources` (`epoch`, `aider`, `arena_agent`,
  `arena_webdev`, `llm_stats`, `hf_lightning`), then any other key in sorted
  order;
- a failing model's gate names follow `evaluate`'s insertion order (`free`,
  `available`, `not_deprecated`, `tool_metadata`, `not_exhausted`), then any
  other key in sorted order.

`passing(row)` is a local copy of the Python `free_model_slot.passing` that
`render_summary` calls; `tests/parity.rs` proves it agrees with the sibling
`agentmesh-ops-free-model-slot` port on every gate combination the two gate
sets have.

## Request boundary

- Scalars interpolate as Python `str()`: `None`, `True`, `False`, and a float
  keeps its `.0` (`52.0`, `78.125`). A missing count renders as `0`, a missing
  lane `rank` as `None`, and a falsy lane or issue id as `ID after copy`.
- A model whose `available` gate is false is not rendered at all, exactly like
  the Python list comprehension; a model failing any other gate is rendered
  with its failing gate names in the rank column.
- A table cell is `raw.3f / percentile.1f` for an independent metric,
  `raw.3f (vendor-reported)` for a vendor metric and `— (status)` when there is
  no raw score.
- A deferred lane-plan row renders as `json.dumps(row, ensure_ascii=False)`
  with `", "` / `": "` separators. `serde_json` keeps object keys sorted, so
  the text matches Python when the dict was built in sorted key order, which
  the lane plan's own rows are (`agent_id`/`issue_id`/`reason`,
  `agent_id`/`reason`/`run_ids`, `agent_id`/`reason`).
- A float renders in the shortest round-trip form with a `.0` on a whole value.
  Scientific notation and integers beyond 64 bits differ from Python and do not
  appear in a ranking snapshot.
- A request that does not match the shapes above — a missing `operation`, a
  `row`/`meta`/`task`/`data` that is not an object, a non-boolean `zero_cost`,
  a non-string `available`/`exhausted` entry, a usage `model` that is not a
  string, a non-scalar field a line interpolates, or a metric/source/envelope
  field the Python function requires — is `invalid_request` with exit 2.
  Python raises on the same inputs.
