# Direct tick status ops crate

Read-only port of the tick health assessment in `direct-tick-status.py`:
`parse_stamp`, `in_flight`, `assess` and `findings`, with the `ATTENTION` set
and `JST` (fixed UTC+9) semantics kept. It never reads a ledger, calls the Task
Scheduler, reads the system clock, sends an alert or changes state. The
controller schedule table (`CONTROLLERS`) and `ledger_rows`, `task_info` and
`collect` stay outside the crate; the caller supplies everything.

The stdio process reads one JSON object and writes one JSON response.
`operation` defaults to `assess`.

```json
{
  "operation": "assess",
  "spec": {"key": "work-queue", "task": "Task-Name", "interval": 10, "limit": 30, "hours": [1, 2, 3]},
  "rows": [{"ok": true, "finished_at": "2026-12-12T10:00:00+09:00"}],
  "task": {"state": "Running", "last_run": "2026-12-12T10:05:00.1234567+09:00"},
  "now": "2026-12-12T10:20:00+09:00"
}
```

- `rows` are preloaded ledger rows in order; the newest `finished_at` must carry
  a UTC offset. `task` is the optional scheduler snapshot (`null` means the task
  is not registered, verdict `missing`). `now` must carry an offset.
- `in_flight` takes the same fields and returns the in-flight object or `null`.
- `parse_stamp` takes `value` and returns the ISO string or `null`; a stamp
  without an offset is read as JST and fractions beyond microseconds are
  truncated, as in Python.
- `findings` takes a `summary` of `{"controllers": [assess results]}`.

Timestamps use the extended ISO 8601 forms (`YYYY-MM-DD[T HH[:MM[:SS[.f]]]]`
with `Z`, `±HH`, `±HHMM`, `±HH:MM` or `±HH:MM:SS`). Basic-format dates, week
dates, and non-string scheduler values read as unparseable, and naive ledger
or `now` stamps are rejected with `invalid_request` instead of Python's
`TypeError`. Ledger scalars (`health`, `reason`, `state`) must be strings,
integers, booleans or null.

Python-generated parity fixtures and the regeneration command are documented
in `testdata/README.md`.
