# Tick coalescing parity fixtures

Each input holds `previous_state` (the prior tick state text, or `null` when no
state file exists) and `now` (the explicit timestamp). The expected file is the
value `coalesced_or_run` returns for that input: the coalesced result object,
`null` when the tick runs, or an `invalid_request` document when the request is
rejected.

The generator imports `run-scheduled-work-queues` from the vault, writes each
`previous_state` to a temporary file and calls the module's real
`coalesced_or_run` with that path, an explicit `now` and a **fake tick**. The
fake tick only counts calls and returns `{"ok": true, "health": "active"}` —
it stands in for `run_tick`, so the oracle takes exactly the branch a real tick
would take while dispatching nothing. The oracle writes only the temp state
file; no controller, ledger, lock or state directory is touched.

The coalesced cases are asserted against the fake tick: a coalesced result must
leave the call count at zero. The rejected cases re-run the oracle and assert
that Python itself raises (`TypeError` for a naive `now`, `ValueError` for
unparseable text) before the fixture is written. The stable `invalid_request`
kind and message are the port's own contract.

Fixture timestamps, state text and issue-independent values are synthetic; there
are no real issue IDs, PR numbers, paths, credentials or live calls.

From the repository root, with `VAULT_SCRIPTS` set to the vault's
`4_Project/Multica-Agent-Strategy/Scripts` directory:

```sh
python -B plugins/ops/run-scheduled-work-queues/testdata/generate_expected.py "$VAULT_SCRIPTS"
cargo test -p agentmesh-ops-run-scheduled-work-queues --test parity
cargo run --quiet -p agentmesh-ops-run-scheduled-work-queues < plugins/ops/run-scheduled-work-queues/testdata/recent-minute.input.json
```

The Rust tests use the checked-in pairs and need neither the vault nor Python.

Case names follow the module's `test-work-queue-tick-coalesce.py`:

- `first-tick` / `no-state`-equivalent first run: no previous state, so the tick
  runs and the response is `null`.
- `recent-minute` — one minute after a finished tick, the case a back-to-back
  queued tick hits; coalesced.
- `equal-timestamp` — finished at exactly `now`; coalesced.
- `just-below-gap` — four minutes less one microsecond; coalesced.
- `exactly-four-minutes` — exactly `MIN_TICK_GAP`; runs.
- `normal-cadence` — six minutes, the normal ten-minute cadence; runs.
- `microsecond-gap` — `now` one microsecond later, so the gap is exactly four
  minutes; runs.
- `future-timestamp`, `future-by-a-microsecond` — state ahead of `now`; run.
- `naive-timestamp`, `missing-finished-at`, `not-json`, `empty-object`,
  `invalid-timestamp-text`, `invalid-timestamp-type`, `state-is-a-list`,
  `state-is-a-string` — unreadable or unusable state never suppresses a tick.
- `utc-offset`, `exactly-four-minutes-other-offset`,
  `now-in-other-offset` — offsets compare as instants, not wall-clock text.
- `offset-seconds`, `offset-seconds-outside-gap` — Python accepts an offset with
  seconds; it still compares as an instant.
- `utc-zulu`, `space-separator` — other accepted `fromisoformat` spellings.
- `now-naive`, `now-invalid`, `now-missing-minutes` — rejected requests.
