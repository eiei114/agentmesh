# Python parity fixtures

Each input is one coalescing decision: `now` is the explicit current timestamp
and `state_text` is the previous tick-state file's text (`null` or absent when
the file could not be read). The expected document is exactly what
`coalesced_or_run` returns when it coalesces, or `null` because the fake `tick`
ran instead.

The generator writes `state_text` to a throwaway file in a temporary directory
and calls the real `coalesced_or_run` with a fake `tick` that raises and an
explicit `now`. It never dispatches a tick, writes controller state, or reads a
live board. From the repository root, with `VAULT_ROOT` pointing at the notes
checkout:

```sh
python plugins/ops/run-scheduled-work-queues/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-run-scheduled-work-queues --test parity
```

Coverage: the zero-gap and just-below-four-minute window, exactly four minutes,
one microsecond past it, a `finished_at` in the future, a naive timestamp, an
invalid timestamp, a missing or non-string `finished_at`, state that is not
JSON / not an object / JSON `null`, an unreadable state file, a UTC offset that
shifts the window (`+09:00` against a `Z` now), the `Z` suffix, `+09` and
`+0900` offsets, a space-separated timestamp, a minutes-only timestamp, and a
state document with extra keys the result must not echo.

Every timestamp above is synthetic; no real issue ID, vault path or live call
appears in a fixture. Fractional seconds are truncated to microseconds, as
`datetime.fromisoformat` does, so a seventh or later digit never changes the
decision.
