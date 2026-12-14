# Review-repair continuation parity fixtures

Expected JSON is generated from the authoritative vault Python implementation
and only synthetic identifiers, run rows, journal entries and timestamps. From
this crate directory, regenerate with:

```powershell
python .\testdata\generate_expected.py `
  --python-source "C:\Users\Keisu\Projects\Notes\obsidian-note\4_Project\Multica-Agent-Strategy\Scripts\resume-review-repairs.py" `
  --vault-scripts "C:\Users\Keisu\Projects\Notes\obsidian-note\scripts"
```

The generator imports the real module, so both vault script directories are on
`sys.path`: `Scripts` holds `resume-review-repairs.py` with its `autopilot_common`
and `daily_delivery_common` imports, and `scripts` holds the `morning_news_common`
they import for `JST`/`now_jst`. Nothing in the ported slice reads Multica, Git
or the network, and the journal cases are written to a temporary directory only
by the oracle.

The corpus covers every branch these functions have:

- `canonical_body`: CRLF normalisation with outer stripping while inner text
  stays exact, and Python's wider whitespace set (`\u001c`-`\u001f`, `\u00a0`,
  `\u2003`), which `char::is_whitespace` omits for the four ASCII separators.
- `latest_completed`: the one newest completed run; a non-terminal row; an empty
  history; a naive `started_at` and an unparsable one; two rows sharing the
  newest instant through different offsets; a newest row that failed; a newest
  id that is not a UUID and one that is uppercase.
- `continuation_plan`: `continuation_outcome_unknown` (and that it wins over an
  exhausted budget), `continuation_state_invalid` for a string, boolean,
  negative and float `attempts` and for an unparsable `resumed_at`,
  `continuation_budget_exhausted` at and past `MAX_ATTEMPTS`, `resumed_at`
  empty (no cool-down), `continuation_cooldown`, the boundary that excludes
  exactly `now - resumed_at == COOLDOWN_HOURS` while one microsecond inside is
  still held, `continuation_native_run_unverified` for a non-completed run, a
  naive stamp and a non-UUID id, and `resume_existing_repair` carrying
  `attempt = attempts + 1`.
- `recovery_health`: `repair_queue_supply_starved` with and without a
  `todo`/`in_progress` row, the attention filter that drops
  `continuation_cooldown`/`continuation_admission_full` while keeping other
  reasons, `repair_continuation_outcome_unknown` from prepared journal files
  with `latest`/`cursor` read apart, the inventory failure for unparsable
  journal text and for a `latest.json` that is not an object or whose
  `attention_required` is not a list, and the source filter that drops a
  member-owned issue, a `managed-review-fix:` dedupe key and a protected
  `release_allowed` issue while a text `"0"` count still counts as truthy.

Every fixture timestamp carries an offset. Python reads an offset-free
timestamp in the process time zone through `astimezone()`, so such a value has
no machine-independent expected JSON; the naive rejection in
`latest_completed` (which never compares the timestamp) is a fixture, and the
rest of the offset-free handling is covered by unit tests only.
