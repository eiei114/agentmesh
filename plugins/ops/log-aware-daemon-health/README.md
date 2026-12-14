# Log-aware daemon health

This crate ports the daemon-log group of
`log_aware_token_efficiency_common.py`: the constants `HEARTBEAT_PATTERNS`,
`RECONNECT_PATTERNS`, `ERROR_PATTERNS` and `WARNING_PATTERNS`,
`_classify_daemon_line`, `_daemon_line_timestamp`, and the deterministic core of
`analyze_daemon_health` — the per-kind counts, `warnings`, `findings`,
`heartbeat_noise`, the scope counters and `time_scope_status`. Result documents,
counter names, warning order, `log_counts` keys, the `time_scope_status`
expression and every `findings` field (including `suggested_action`,
`severity`, `downgraded` and `false_positive_patterns`) match Python. Python
remains authoritative until a separate owner decision switches a controller.

Log discovery and reading stay outside the crate. `_daemon_log_paths`, the
`max_log_bytes` byte budget, the seek, the mid-line tail trim and the
`daemon_log_read_failed` warnings belong to the vault wrapper: a request carries
the lines or tail text it already read, plus `log_bytes_scanned`,
`log_scan_truncated`, `daemon_status`, the online runtimes and any read
warnings it collected. Daemon restart, Multica calls and alerting are not in the
crate either.

The sibling `agentmesh-ops-log-aware-session-usage` crate ports the
usage-producing group of the same Python module; the two share no file.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `classify_daemon_line` | `line` | `"error"`, `"warning"`, `"heartbeat"`, `"reconnect"` or null |
| `daemon_line_timestamp` | `line` | ISO-8601 string or null |
| `daemon_patterns` | none | `{ "heartbeat": [...], "reconnect": [...], "error": [...], "warning": [...] }` |
| `analyze_daemon_health` | `lines` or `text`, `log_bytes_scanned`, `log_scan_truncated`, `daemon_status`, `runtime_online` or `online_runtime_count`, `since`, `until`, `warnings` | health summary |

`analyze_daemon_health`:

- `lines` is the already-split tail and wins over `text`; `text` is split the
  way `str.splitlines` splits, so `\r\n`, `\r`, `\v`, `\f`, `\x1c`–`\x1e`,
  `\x85`, `\u2028` and `\u2029` all end a line.
- `log_bytes_scanned` (default 0) and `log_scan_truncated` (default false) are
  echoed; the wrapper counted them while reading.
- `daemon_status` defaults to `unknown`, as Python's missing probe does.
  `runtime_online` is the runtime list the wrapper fetched, counted by
  `str(status or "").lower() == "online"`; `online_runtime_count` is the
  alternative when the caller already counted.
- `since` / `until` must be ISO-8601 timestamps that carry an offset.
- `warnings` carries the read-failure warnings the wrapper already appended.
  They come first, then `undated_daemon_lines_excluded_from_time_window`, then
  `daemon_log_scan_partial_byte_budget`, exactly as Python appends them.

Classification rules, in Python's order:

- A line whose left-stripped text starts with `{` is an envelope. A value that
  is not JSON yields no kind. Severity comes from `level` or `severity`
  (the first truthy one), lowercased: `error|fatal|panic|err` → `error`,
  `warn|warning|wrn` → `warning`. Otherwise only `message` / `msg` is
  inspected: `agent stderr` or `agent stdout` suppresses the line (no kind),
  then the heartbeat patterns, then the reconnect patterns, else no kind.
- A plain line with a `(?:^|\s)(DBG|INF|WRN|ERR|FTL|PNC|DEBUG|INFO|WARN|ERROR|FATAL)(?:\s|$)`
  level token is `error` for `ERR|FTL|PNC|ERROR|FATAL` and `warning` for
  `WRN|WARN`; `agent stderr` / `agent stdout` in a line with any other level
  token suppresses it. Heartbeat and reconnect patterns apply next, and the
  bare `ERROR_PATTERNS` / `WARNING_PATTERNS` keyword fallback applies only when
  the line had no level token.
- Undated and out-of-window lines are counted but never classified. Without
  bounds every line is classified, and only dated lines count as scoped.

Bounds that differ from Python, all recorded because Python would answer with a
value the port cannot reproduce:

- matching is ASCII-case-insensitive: `re.IGNORECASE` also folds some non-ASCII
  letters, which no daemon log message uses;
- the plain-line level token and the `\b` word boundaries follow Python's
  Unicode `\s` / `\w` sets through Rust's `char::is_whitespace`,
  `char::is_alphanumeric` and `_`;
- `datetime.fromisoformat` is implemented for the extended ISO-8601 shape a log
  carries: any single date/time separator, optional seconds, a `.` or `,`
  fraction truncated to microseconds, and a `Z` or `±HH[:MM[:SS]]` offset. The
  compact (`20260705T100000`) and week-date (`2026-W27-7`) forms Python also
  accepts are not parsed, and would be recorded as an undated line;
- a JSON envelope whose `level`, `severity`, `message` or `msg` is an array or
  object is searched through a best-effort `repr` of that value; Python's
  `repr` escaping differs for exotic strings, so such a line is not guaranteed
  to classify identically;
- a naive `since` / `until`, an unparseable bound and a lower bound above the
  upper bound all return `invalid_request` with the message
  `malformed input value`, where Python raises `ValueError`.

The library and binary are pure and do not open files, run a shell, make
network requests, call Multica or touch Git.
