# Scheduled work-queue tick coalescing

This crate ports the `recent_tick` decision and the coalesced branch of
`coalesced_or_run` from the vault's `run-scheduled-work-queues.py`. Python
remains authoritative for the tick itself.

`MIN_TICK_GAP` is pinned as `MIN_TICK_GAP_SECONDS` — four minutes. A
coalescing decision needs only the previous tick state text and an explicit
timestamp, so the caller supplies both:

- `previous_state` — the state file's text, or `null` when the file is absent.
  Python's `recent_tick` signature includes the path, but the port never reads
  it: an unreadable file and an absent file are the same input.
- `now` — the explicit timestamp the caller would pass as `now`.

The response is the Python function's own value: the coalesced result object
when the previous tick finished no earlier than `now` and less than four
minutes before it, and `null` when the tick must run:

```json
{
  "ok": true,
  "health": "coalesced",
  "reason": "previous_tick_finished_recently",
  "previous_finished_at": "2026-11-05T06:59:00+00:00",
  "todo_started": 0
}
```

Rules that follow Python:

- `previous_finished_at` is the state's `finished_at` **verbatim**, not a
  normalized timestamp.
- The gap compares aware instants, so a state written with a UTC offset
  (`+09:00`, `Z`, or an offset with seconds) is measured against `now` in
  whatever offset the caller supplies.
- Exactly four minutes is not coalesced; one microsecond less is. A state
  finishing at the same instant as `now` is coalesced, and a future timestamp
  is not.
- A naive `finished_at`, an unreadable or non-object state, a missing or
  non-text `finished_at`, and an unparseable timestamp are all "no recent tick".
- A naive or unparseable `now` is rejected as `invalid_request`: Python compares
  aware and naive datetimes only by raising `TypeError`, and the caller
  normally passes `datetime.now(timezone.utc)`.

Nothing here runs, schedules or records a tick: there is no dispatch, no state
write, no lock, no Multica call, no git, no network and no file access.

The request shape and error keys are a port convention, not a Python dict:
both keys are required, `previous_state` must be a string or `null`, `now` must
be a string, and a rejected request answers
`{"error": {"kind": "invalid_request", "message": ...}}` with exit code 2.
See `testdata/README.md` for the fixture generator.
