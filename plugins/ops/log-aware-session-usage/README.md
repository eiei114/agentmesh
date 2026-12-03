# Log-aware session usage

This crate ports the usage-producing group of
`log_aware_token_efficiency_common.py`: `session_id_from_path`,
`parse_session_timestamp`, `issue_key_from_workdir` with the module constant
`ISSUE_WORKDIR_PATTERN`, `_session_in_window`, `extract_session_usage` and the
cost helpers it calls (`known_cost_usd`, `summarize_costs`, `format_cost_usd`).
Result documents, counters, warning order, the `unknown` provider/model
fallback, `usage_by_model` ordering and six-decimal cost rounding match Python.
Python remains authoritative until a separate owner decision switches a
controller.

The sibling `agentmesh-ops-orphan-session-summary` crate consumes usage rows;
this crate produces them. Session-file reading, `~/.multica` lookups and every
other disk access stay outside the crate: a request carries the facts the vault
wrapper would have taken from the file.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `extract_session_usage` | `session_file`, optional `exists` (default true), `size_bytes`, `stat_error`, `read_error`, `text` or `lines` | usage record |
| `session_id_from_path` | `path` | string |
| `parse_session_timestamp` | `path` | ISO-8601 string or null |
| `issue_key_from_workdir` | `value` | issue key or null |
| `issue_workdir_pattern` | none | `{ "pattern": ..., "ignore_case": true }` |
| `tool_loop_patterns` | none | array of pattern sources |
| `session_in_window` | `path`, `mtime` (unix seconds or null), `since`, `until` | boolean |
| `known_cost_usd` | `row` | number or null |
| `summarize_costs` | `rows` | cost summary object |
| `format_cost_usd` | `value` | string |

`extract_session_usage` checks the file facts in the Python order: `exists`
false returns `session_file_missing`, then `stat_error` returns
`session_stat_failed:<reason>`, then `read_error` returns
`session_read_failed:<reason>` with `size_bytes` already recorded. `session_file`
is echoed verbatim, and `session_id` is its stem. `lines` wins over `text` when
a caller supplies both; it must be the already-split result.

`session_in_window` takes the mtime a stat would have returned. Python's
file-name timestamp still wins over it, and a null `mtime` is the failed-stat
case, which is outside the window. `since` and `until` are ISO-8601 timestamps
that must carry an offset.

Where Python raises on a malformed input value, the port returns
`invalid_request` with the message `malformed input value`.

Bounds that differ from Python:

- integers are held as `i128` and output integers must fit `i64`; `int()` text
  accepts an optional ASCII sign and digits with underscores between them;
- a JSON literal `NaN`, `Infinity` or `-Infinity` is not accepted by the port's
  JSON reader, so such a line counts as malformed;
- `Path` handling keeps Windows semantics: both `/` and `\` separate, trailing
  separators are dropped, and `.` / `..` segments are not normalized;
- `ISSUE_WORKDIR_PATTERN` is matched with ASCII digits and ASCII hexadecimal
  letters, and `issue_key_from_workdir` stringifies scalar values only;
- `format_cost_usd` accepts a string, number, boolean or null value and rejects
  a list or object, where Python would print its `repr`;
- tool-loop indicators are searched in `json.dumps` text whose object keys are
  sorted, while Python keeps insertion order. The three patterns are word
  searches that no key order can move across a `", "` separator, so a match
  cannot depend on it.

The library and binary are pure and do not open files, run a shell, make
network requests, call Multica or touch Git.
