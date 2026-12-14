# Log-aware recommendation ranking and work-unit aggregate

This crate ports one function group of
`log_aware_token_efficiency_common.py`: `_nearest_rank_percentile`,
`summarize_work_unit_events` and `score_log_aware_recommendations`, together with
the `format_cost_usd` text the recommendation `evidence` strings print. The
module's other groups already live in sibling crates — `log-aware-session-usage`,
`log-aware-agent-attribution`, `log-aware-daemon-health`,
`log-aware-feedback-session-join` and `orphan-session-summary` — and this crate
neither edits nor depends on them. Python remains authoritative until a separate
owner decision switches a controller.

The crate is pure: the request carries `controller_summary`, `session_join`,
`live_samples`, `daemon_health`, `work_unit_summary` and `agent_task_attribution`
exactly as the vault wrapper built them. No file, `~/.multica`, git, network or
Multica access, and no live mutation.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `nearest_rank_percentile` | `values`, `percentile` | integer |
| `summarize_work_unit_events` | `events` | aggregate object |
| `score_log_aware_recommendations` | `controller_summary`, optional `session_join`, `live_samples`, `daemon_health`, `work_unit_summary`, `agent_task_attribution`, `top_n` (default 10) | ranked recommendation list |

## What matches Python

`_nearest_rank_percentile` clamps each value with `max(0, int(value))`, ranks
with `max(1, min(len, int(percentile * len + 0.999999)))` and returns `0` for an
empty list. The `0.999999` epsilon is load-bearing: `[1, 2, 3, 4, 5]` at 0.95
ranks the fifth value in Python and would rank the fourth without it. A boolean
value counts as `1` and a float truncates toward zero, as `int()` does.

`summarize_work_unit_events` counts `str(event.get(...) or "").strip()` values
only when they are non-empty after stripping, counts `work_unit_override` only
for a literal JSON `true`, sums `int(... or 0)` for `work_unit_split_required_count`,
and samples `run_duration_seconds` / `message_count` only when the value is a
number `>= 0`. Booleans are instances of `int` in Python, so a JSON `true` is
sampled as `1` and a `false` as `0`.

`score_log_aware_recommendations` reproduces every branch with its exact
`evidence` and `suggested_action` text:

- `token_hotspot`, `no_candidate_churn` (count ≥ 10 and rate ≥ 0.5),
  `duplicate_cache_opportunity` (≥ 3), `scan_budget_hotspot` (≥ 50);
- the `coderabbit-monitor` `prefilter_skip_count` split into
  `coderabbit_prefilter_effective` (≥ 5 skips and at most that many GitHub
  checks) versus `coderabbit_prefilter_measurement`;
- `review-feedback-harvester` `handoff_cooldown_effective` (≥ 3);
- `orphan_sessions` from `session_join.orphan_session_count`;
- `live_local_usage_mismatch`, whose evidence is
  `json.dumps(mismatch, ensure_ascii=False, sort_keys=True)`;
- `daemon_health_noise` for a `downgraded` finding, and `daemon_health_action`
  for `daemon_reconnect_loop` / `daemon_error_noise` / `daemon_not_running`;
- `work_unit_split_pressure` (terminal `split_required` plus the admission
  count), `productive_stall` (rank `stalled * 2`);
- `agent_cost_hotspot` over the first three `agent_summary` rows, skipping a
  `cost_share` below `0.1`; `agent_attribution_gap` below a `0.9` matched rate;
- the four `window_error_code_counts` mappings, each needing a count of at
  least `3`.

The `controller_boost` multipliers (`review-feedback-harvester` 1.25,
`coderabbit-monitor` 1.15) are applied as `int(float(rank_key) * boost)` before
the descending, stable sort, then the `top_n` slice is taken and `rank_key` is
dropped from every returned row. Truncation, not rounding, therefore decides
where a boosted row lands.

## Object key order

A request object reaches the crate as a `serde_json` map, which keeps keys
sorted, while Python keeps insertion order. The list order is built from two
object iterations — `controller_summary` and `window_error_code_counts` — so the
crate iterates those in stored key order. The vault wrapper builds
`controller_summary` by iterating `sorted(controller_counts)`, the same order, and
a difference can only reorder recommendations that already share a `rank_key`.
`testdata/README.md` records the boundary and the fixture that pins it.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p agentmesh-ops-log-aware-recommendations --test parity
```

The parity suite compares every `testdata/*.expected.json` from the Python
implementation through `agentmesh_ops_kit::check_parity`, and again through the
stdio binary.
