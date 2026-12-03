# Log-aware daemon health parity fixtures

Expected files are generated from the vault's read-only
`log_aware_token_efficiency_common.py` implementation. From the AgentMesh
repository root in Git Bash, run:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts python plugins/ops/log-aware-daemon-health/testdata/generate_expected.py
```

That is the exact command used to generate the checked-in expected files. If
your vault checkout is elsewhere, substitute the directory containing
`log_aware_token_efficiency_common.py`:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="/path/to/your/vault/4_Project/Multica-Agent-Strategy/Scripts" python plugins/ops/log-aware-daemon-health/testdata/generate_expected.py
```

The generator reads every `*.input.json` here and rewrites the matching
`*.expected.json` from the Python functions. `classify_daemon_line` and
`daemon_line_timestamp` call `_classify_daemon_line` and
`_daemon_line_timestamp` directly, and `daemon_patterns` prints the four
module pattern tuples.

`analyze_daemon_health` is driven through the real
`common.analyze_daemon_health`, not a reimplementation. The generator hands it a
fake `~/.multica` directory whose one `daemon.log` replays the request's lines
and whose `stat`/`open` answer the byte budget, so Python's own seeking,
mid-line tail trim and truncation flag run unchanged. Two request fields exist
only for that replay:

- `partial_prefix` is the bytes of a line the byte budget cut in half. The
  generator writes `partial_prefix + "\n" + lines` and sets `max_log_bytes` so
  the read starts one byte past the prefix, which is how a tail that begins
  mid-line is dropped;
- `warnings` entries of the form
  `daemon_log_read_failed:<name>:<error>` become a second fake log file whose
  `open` raises that error, so Python appends the same read warning the request
  declares.

The generator refuses a fixture whose declared `log_bytes_scanned` or
`log_scan_truncated` is not what Python derived, so a request can never carry a
scanned-byte count the real wrapper would not have seen.

The fixtures are synthetic: no real daemon log text, host names, runtime ids,
vault paths or credentials. Timestamps are 2026-07-05, runtime ids are `rt-1` /
`rt-2`, and the only log file names are `daemon.log` and `daemon-retired.log`.
They cover the vault test this slice reuses
(`test_analyze_daemon_health_reconnect_and_downgrade`, whose three assertions
are repeated in `tests/parity.rs`) plus:

- a JSON `error` envelope, a JSON `warn` envelope, a JSON envelope whose
  message quotes `agent stderr` (suppressed, not counted) and one quoting
  `agent stdout`, an unparseable envelope, a JSON array that is a plain line,
  and an envelope whose `level` is a container so Python keeps reading
  `message`;
- a plain `WRN` level, a plain `ERR` level, a plain line with an `error`
  keyword and no level token, a plain line with a `warning` keyword, a `DBG`
  line whose keywords the level token suppresses, an `ERRORING` token that is
  not a level, an `daemon_error_count` word-boundary miss, an empty line;
- `keep-alive`, `ping`, `keepalive ping`, `reconnect attempt` and
  `connection lost` keyword matches;
- JSON `time`, `timestamp` and `ts` fields, a naive timestamp, a missing
  timestamp, a numeric `time`, an empty `time` falling back to `timestamp`, a
  fraction longer than microseconds, hour 24, and the plain-line forms with a
  `T` separator, a space separator, a colon-less offset, a fraction, a date
  without a time and no timestamp at all;
- reconnect counts of 4 and 5, heartbeat counts of 19 and 20, 20 heartbeats
  broken by one error, `daemon_status: running` with an online runtime and no
  findings, an offline runtime beside an online peer, and an
  `online_runtime_count` given directly;
- an out-of-window line with `since`, an `until` bound, both bounds, an
  undated line with `since` (warning plus `unknown` status), an undated line
  next to a scoped line (`partial`), a naive `time`
  value, a truncated tail (`log_scan_truncated` with the partial-budget
  warning), a read warning (`partial`), empty input, a lower bound above the
  upper bound, a naive bound and an unparseable bound.

Both malformed bounds are expected as
`{"error": {"kind": "invalid_request", "message": "malformed input value"}}`,
which is how the port reports the `ValueError` Python raises.

The expected files were generated on Windows with Python 3.14.

The Rust library and stdio binary are pure: they perform no file, shell,
network, Multica or Git operations. The parity test reads these fixtures from
the crate's `testdata/` directory only.
