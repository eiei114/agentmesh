# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash (or run the two commands on their own lines in PowerShell):

```bash
python plugins/ops/agentmesh-weekly-summary/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/agentmesh_weekly_summary.py"
cargo test -p agentmesh-ops-agentmesh-weekly-summary --test parity
```

The generator imports only `agentmesh_weekly_summary.py` (by path, with
`importlib`, so no controller, ledger writer, exit verifier or Multica call
runs) and writes one `.input.json`/`.expected.json` pair per case. Every expected
file is the module's own return value for the matching call: an `iso_week_id`
request becomes that function's `day`, a `summarize_events` request becomes its
keyword arguments (minus `op`), and a `render_weekly_markdown` request becomes
its `summary`. A Rust result that differs from Python therefore fails the suite
instead of quietly agreeing with a hand-written expectation.

`render_weekly_markdown` returns a string, and the issue requires the rendered
text itself to be compared byte for byte, so a renderer case also gets an
`.expected.md` file: the exact text Python returns, written with `newline=""`
(the Markdown ends with one LF). `testdata/.gitattributes` pins `eol=lf` for
those files so a Windows checkout's line-ending conversion cannot turn the
comparison into a false failure. The summarize cases marked in the generator
carry one too, so the renderer's branches are pinned against Python's text and
not only against its JSON. `tests/parity.rs` asserts both files agree, and that
every `.expected.md` belongs to a case.

Inputs are synthetic: `synthetic-feedback-events.jsonl` source names, `AM-nnn`
candidate keys and `v0.2.0-dev.n` toolchain tags — no real ledger line, snapshot
hash, issue id or agent name.

The reused Python tests build their timestamps from `datetime.now()`; the
fixtures pin them to `2026-11-30`/`2026-12-01` inside `2026-W49` so the expected
JSON and the rendered text stay stable. The assertions those tests make are
unchanged.

## Cases reused from `test_agentmesh_weekly_exit_verifier.py`

These are the summary cases that stay inside `summarize_events` /
`render_weekly_markdown`:

| Python test | Case here |
| --- | --- |
| `test_fixtures_do_not_qualify_gate` | `fixtures-do-not-qualify-gate` |
| `test_live_counts_and_thresholds` | `live-counts-and-thresholds` |
| `test_gate_evidence_is_scoped_to_current_pin` | `gate-evidence-is-scoped-to-current-pin` |

Their assertions are also ported to Rust in `tests/parity.rs`
(`reused_python_test_assertions`), so they hold even when the fixture directory
changes.

## Out of scope for this slice

These cases in the same Python file drive the CLI or the exit verifier, not the
aggregate or its renderer:

| Python test | Why it is out of scope |
| --- | --- |
| `test_cli_json_summary_from_temp_ledger` | Spawns `summarize-agentmesh-dogfood-week.py` against a temporary ledger directory; the ledger globbing and JSONL reading (`load_agentmesh_events`) stay in the vault wrapper. |
| `test_verifier_infra_ok_without_require_complete` | Spawns `verify-agentmesh-dogfood-exit.py`, which also shells out to the AgentMesh repository. |
| `test_require_complete_fails_while_gates_open` | Same verifier process and its exit code 3. |

## Synthetic cases the Python tests imply but do not cover

- `synthetic-autopilot-event-excluded-by-live-only`: `synthetic: true` on an
  `autopilot` run, which only the `live_only` filter removes.
- `single-latency-sample-percentile`: one sample, so p50 and p95 are that sample
  rather than an interpolation.
- `gate-scope-empty-when-tags-differ`: every event carries a different
  `toolchain_tag`, so the gate scope is empty, `qualified` is false and
  `checks.p95_latency_ms` is false on an absent p95.
- `unparseable-ts-dropped`: `not-a-timestamp`, `2026-02-30…` and a null `ts`
  count as runs but never as days.
- `null-week-id-applies-no-week-filter` /
  `empty-string-week-id-applies-no-week-filter` / `week-filter-drops-other-weeks`:
  both falsy `week_id` values leave the week unfiltered and echo as written,
  and `filter_week` then keeps only the named ISO week.
- `timestamp-forms-parsed-like-python` /
  `timestamp-forms-scope-the-week-like-python`: the timestamp shapes
  `datetime.fromisoformat` accepts beyond the extended form a ledger writes — a
  separator of any kind, comma fractions, basic times, basic and week dates, an
  offset with seconds — and the two that move an event into another ISO week: a
  written hour of 24 and a week date.
- `float-spelling-success-rate-one`, `float-spelling-empty-rates-null`,
  `float-spelling-interpolated-percentile`,
  `float-spelling-parity-rate-one-third`: one case per value kind — an integer
  rate spelled `1.0`, rates and percentiles that are `null`, rank interpolation
  to `19.5`, and `1/3` as `0.3333333333333333`.
- `float-roundtrip-seventeen-digit-latency`: a latency with 17 significant
  digits, which only parses to Python's `f64` with serde_json's
  `float_roundtrip` feature on.
- `render-qualified-gate`: 100 live runs over seven days on one pin, the one
  branch where `qualified` is true, and its rendered table.
- `gate-latency-absent-fails-p95-check`: a gate-scoped run without a latency
  sample, so the empty-guard fails the check and the rendered row shows `None`.
- `authority-mode-echoed`: a non-`python` authority mode is echoed, not
  classified.
- `iso-week-id-year-boundary`, `iso-week-id-january-first-day`,
  `iso-week-id-last-week-of-previous-year`: `2026-W53` from both sides of the
  year, and `2026-W01`.
- `render-summary-only`: the `render_weekly_markdown` op on its own, without a
  summarize request in the case.
