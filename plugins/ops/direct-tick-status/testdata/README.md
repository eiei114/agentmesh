# Direct tick status parity fixtures

The cases are synthetic: task names, ledger rows and scheduler snapshots are
invented, and no live ledger, scheduler, session or clock is read.

Every `*.expected.json` is produced by calling the real Python functions
`assess`, `in_flight`, `parse_stamp` and `findings` in
`direct-tick-status.py` (vault `4_Project/Multica-Agent-Strategy/Scripts/`).
The `*.input.json` files are written by the same generator; the
`findings-*` inputs embed the Python `assess` results.

To regenerate, run this exact command from this crate's `testdata` directory
(Python 3 with the vault `Scripts` directory importable by path):

```sh
python generate_fixtures.py --implementation "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/direct-tick-status.py"
```

Cases cover: a missing task; stale inside but silent outside the supplied
hours; the scheduled-gap (`00:xx`) allowance; an in-flight tick within and past
its limit; three failures taking priority over an in-flight tick; offset and
seven-digit scheduler timestamps (with and without an offset); a scheduler
`last_run` not newer than the ledger; `round(minutes, 1)` half-even rounding;
`health`/`ok` variants; held sources; review wake-ups; and `findings`.

`tests/parity.rs` feeds each input through the crate's stdio handler and
compares it with the Python output.
