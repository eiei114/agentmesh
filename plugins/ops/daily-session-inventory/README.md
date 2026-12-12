# Daily session inventory ops crate

This crate ports the deterministic core of the daily session inventory from
`daily-ai-kickoff.py`: `DAILY_ORPHAN_TOP`, `DAILY_ORPHAN_TOKEN_THRESHOLD`,
`daily_session_inventory_args` and the JSON-result handling of
`run_daily_session_inventory`. It never starts `summarize-autopilot-metrics.py`,
a subprocess or an `--apply` operation, and it touches no file, Multica, network
or Git state. The caller supplies the JST calendar `now` and the runner's exit
status, stdout and stderr.

The stdio process reads one JSON object and writes one JSON response:

- `{"op": "args", "now": "2026-08-13T07:00:00+09:00"}` returns
  `{"script", "args"}`, the runner script name and its argument list.
- `{"op": "decide", "now": ..., "runner": {"status", "stdout", "stderr"}}`
  returns `{"status", "summary", "stderr"}`. A nonzero runner status keeps
  stderr and an empty summary; malformed or non-object output fails closed with
  status 2 and `invalid session inventory JSON: ...`.

`now` must carry a UTC offset; an offset-less timestamp is rejected as an
invalid request.

Python-generated parity fixtures and their regeneration command are documented
in `testdata/README.md`. `cargo test -p agentmesh-ops-daily-session-inventory`
compares every fixture through `agentmesh_ops_kit::check_parity`.
