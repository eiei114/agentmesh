# Scheduled work-queue tick coalescing

This crate ports the coalescing window of `run-scheduled-work-queues.py`, the
vault controller that runs one scheduled work-queue tick: the `recent_tick`
check and the coalesced result branch of `coalesced_or_run`. Python stays the
authority; nothing here dispatches, schedules or records a tick.

The caller supplies two things the controller would otherwise read from disk
and the clock:

- `state_text`: the previous tick-state file's text. `null` or an absent key
  means the file could not be read, which Python also treats as "no recent
  tick".
- `now`: the explicit current timestamp, as an ISO-8601 string with a UTC
  offset.

The result is Python's coalesced dictionary, or `null` when this tick must run:

```json
{
  "now": "2026-11-12T18:03:00+00:00",
  "state_text": "{\"finished_at\": \"2026-11-12T18:00:00.250000+00:00\", \"health\": \"idle\"}"
}
```

```json
{
  "ok": true,
  "health": "coalesced",
  "reason": "previous_tick_finished_recently",
  "previous_finished_at": "2026-11-12T18:00:00.250000+00:00",
  "todo_started": 0
}
```

Rules that follow Python:

- `MIN_TICK_GAP` is pinned to four minutes. A tick coalesces when the gap from
  `finished_at` to `now` satisfies `0 <= gap < 4 minutes`, so an equal timestamp
  coalesces and exactly four minutes does not.
- A negative gap (a `finished_at` in the future) does not coalesce.
- A naive `finished_at` does not coalesce, because Python compares against an
  aware `now` only when the parsed value carries a timezone.
- Unreadable state does not coalesce: state that is not JSON, not an object, or
  `null`; a missing, non-string or invalid `finished_at`; an absent file.
- `previous_finished_at` is the state's `finished_at` text verbatim, offset
  included, not a normalised value. Other state keys are never echoed.
- Absolute time decides, so `18:00:00+09:00` compared with `09:02:00Z` is a
  two-minute gap.

Timestamp shapes accepted where Python's `datetime.fromisoformat` accepts them
here: `T` or space between date and time, optional seconds, an optional
fractional second truncated to microseconds, and an offset of `Z`, `+HH`,
`+HH:MM`, `+HHMM` or `+HH:MM:SS`. Lowercase `z` and surrounding whitespace are
rejected exactly as Python rejects them. The local basic ISO form (`20261112T…`)
is not accepted; the controller never writes it.

Known bounds: the caller must pass an aware `now`, otherwise the request is
`invalid_request`; Python would raise instead of returning a document.
`state_text` must be a string or `null`. See `testdata/README.md` for fixture
generation and coverage.
