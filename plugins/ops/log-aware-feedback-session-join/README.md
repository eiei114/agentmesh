# Log-aware feedback-to-session join

This crate ports the join group of `log_aware_token_efficiency_common.py`:
`normalize_path`, `_event_session_paths`, `_event_join_keys`, `_unique_strings`,
`_compact_joined_record` with the `known_cost_usd` provenance rule it calls,
and `join_sessions_with_feedback`. Result document keys, join precedence,
compaction drops, ordering and warning order match Python. Python remains
authoritative until a separate owner decision switches a controller.

The sibling `agentmesh-ops-log-aware-session-usage` crate produces the session
usage rows and `agentmesh-ops-orphan-session-summary` ranks the orphans. This
crate consumes those rows and decides which feedback event belongs to which
session. Session-file reads, `~/.multica` lookups and every Multica call stay
outside the crate: a request carries the already-built `session_records` and
`events` arrays plus `top_n`.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Request fields | Result |
| --- | --- | --- |
| `join_sessions_with_feedback` | `session_records`, `events`, optional `top_n` (default 10) | join document |
| `event_join_keys` | `event` | `issue_keys`, `run_ids`, `pr_urls`, `same_scope_keys` |
| `event_session_paths` | `event` | normalized `session_file` paths |
| `unique_strings` | `values` | trimmed, de-duplicated strings |
| `compact_joined_record` | `event`, `session` (object or null), `join_method` | compacted record |

Join precedence per event:

1. `session_file`, normalized once and matched against the normalized session
   map. A path that is not in the map appends
   `missing_session_file:<normalized path>` to `missing_session_warnings` while
   the event can still join through the later methods.
2. `issue_key_workdir`: the first not-yet-matched session for an issue key,
   sessions sorted by `modified_at` then `session_file`, compared
   case-insensitively against the upper-cased key.
3. `issue_key_context`, `run_id_context`, `issue_pr_context`, `same_scope_context`,
   applied in that order so the last matching method wins. Each only asks
   whether this event is in the key's event list.

`_compact_joined_record` omits `None`, `""`, `[]`, `0` and `0.0` values, falls
back through `controller`/`source`, `routed_agent`/`agent_selected`/
`route_selected` and `result_type`/`feedback_code`, computes
`local_total_tokens`, `event_total_tokens` and both `known_cost_usd` values on
the session-first ordering, and de-duplicates `warnings` preserving order.

The result document always carries `joined_count`, `joined_session_count`,
`join_method_counts`, `joined_records` (event order), `top_token_events`
(`top_n`, sorted by local tokens, then event tokens, then both costs,
descending), `orphan_sessions` (first `top_n` unmatched sessions),
`orphan_session_count` (all unmatched, never capped), `matched_session_paths`
(sorted) and `missing_session_warnings` (emission order).

Where Python raises `TypeError`, `ValueError` or `AttributeError` on a
malformed value, the port returns `invalid_request` with the message
`malformed input value`.

Bounds that differ from Python:

- integers are held as `i128` and output integers must fit `i64`; `int()` text
  accepts an optional ASCII sign and digits with single underscores between
  them;
- a JSON literal `NaN`, `Infinity` or `-Infinity` is not accepted by the port's
  JSON reader;
- a key list (`selected_issue_keys`, `pr_urls`, ...) and a `warnings` value must
  be JSON arrays; Python would iterate a stray string character by character;
- `_unique_strings` and the `modified_at` sort key stringify scalars only; a
  list or object there is rejected where Python would build its `repr`;
- `normalize_path` keeps Windows semantics: both `/` and `\` separate, repeated
  separators and `.` segments collapse, a trailing separator is dropped, and
  `~` is not expanded because the crate reads no environment;
- a negative `top_n` follows Python's slice, so it drops that many items from
  the end of each capped list.

The library and binary are pure and do not open files, run a shell, make
network requests, call Multica or touch Git.
