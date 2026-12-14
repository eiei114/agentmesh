# Log-aware agent session attribution

This crate ports one deterministic group from
`log_aware_token_efficiency_common.py`:
`attribute_sessions_to_agent_tasks`, `normalize_path` as the session-to-task
join uses it, and the cost helpers it calls (`known_cost_usd`,
`summarize_costs`). Document totals, per-agent rows, row order, ratio rounding,
the compact unmatched-session shape and `raw_conversation_fields_collected`
match Python. Python remains authoritative until a separate owner decision
switches a controller.

Multica task collection (`collect_multica_agent_tasks`,
`collect_multica_issue_task_attribution`, the task-attribution sidecar cache)
and session-file reads stay outside the crate: a request carries the compact
task records and the session records the vault wrapper already built, so the
library and the stdio binary are pure. The sibling
`agentmesh-ops-log-aware-session-usage` crate produces those session records;
this crate consumes them and does not depend on its internals. Its request also
carries each session's `estimated_cost_usd` / `missing_usage` facts as Python
computed them.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `attribute_sessions_to_agent_tasks` | `session_records`, `task_records`, optional `top_n` (default 10) | attribution document |

`session_records` and `task_records` are the Python compact shapes:
`session_file`, `total_tokens`, `missing_usage`, `estimated_cost_usd`,
`metering_status`, `cost_status`, `known_cost_usd`, `usage_by_model` on a
session; `agent_name` / `agent_id`, `task_id`, `status`, `kind`, `session_file`,
`completed_at`, `error_code` and `in_window` on a task. Both are joined on
`normalize_path(session_file)`.

What the port reproduces:

- a second task for the same normalized session path counts
  `duplicate_session_task_links` and only replaces the kept task when its
  `completed_at` text sorts later (`<=` keeps the current one);
- the per-agent rollup of `session_count`, `sessions_missing_usage`,
  `total_tokens`, `estimated_cost_usd`, the mapped task-id set, mapped status
  counts, and the provider / `provider/model` token counters with the
  `unknown` fallback;
- in-window task facts from tasks whose `in_window` is true, using the
  `failed|error`, `cancelled|canceled` and `completed|done|success|succeeded`
  status sets, with `window_failure_rate` on the `completed + failed`
  denominator and `0.0` when it is zero;
- agent rows ordered by `estimated_cost_usd` then `total_tokens`, both
  descending, with `cost_share`, `tokens_per_mapped_completion`,
  `cost_per_mapped_completion_usd`, `top_providers` and `top_models` (three
  each, `most_common` order);
- document totals, the `summarize_costs` fields, matched and unmatched rates,
  the summed window error codes, `agent_summary` capped at `top_n`,
  `unmatched_top_sessions` ordered by tokens then cost, and
  `raw_conversation_fields_collected: false`.

`top_n` slices the agent summary and the unmatched list only; the document
totals always cover every record. A negative `top_n` drops rows from the end,
as Python's slice does.

Where Python raises on a malformed input value, the port returns
`invalid_request` with the message `malformed input value`.

Bounds that differ from Python:

- integers are held as `i128` and output integers must fit `i64`;
- `normalize_path` does not expand `~` because the crate reads no environment;
- Python's `str()` of a non-integer number is replaced by Rust's shortest
  round-trip text, which differs only in exponent formatting;
- `tokens_per_mapped_completion` uses the same ties-to-even `round()` as Python,
  then writes an integer, so a value beyond `i64` fails instead of printing;
- a `usage_by_model` entry and a session must be objects; Python would raise
  `AttributeError` on anything else, and the port reports the same malformed
  input.

The library and binary are pure and do not open files, run a shell, make
network requests, call Multica or touch Git.
