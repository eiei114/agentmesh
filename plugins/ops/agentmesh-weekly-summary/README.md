# Weekly dogfood aggregate and shadow-gate evidence

This crate ports `agentmesh_weekly_summary.py`: the weekly AgentMesh dogfood
metrics and the shadow-promotion gate evidence that
`summarize-agentmesh-dogfood-week.py` and `verify-agentmesh-dogfood-exit.py`
consume. Python stays the authority until a separate owner decision switches the
controller.

Ported:

- `AGENTMESH_EVENT_TYPE`, `MISMATCH_KINDS`, `SUCCESS_KINDS`,
  `NON_EMPTY_HINT_KINDS`, `GATE_SHADOW`, `WEEK_ID_RE` (`WEEK_ID_PATTERN` plus
  `is_week_id`), with membership exactly as Python defines it;
- `iso_week_id`, `parse_ts` (the trailing-`Z` rewrite, the `None` fallback and
  the timestamp shapes `datetime.fromisoformat` accepts, listed under
  [Known boundaries](#known-boundaries)), `_percentile` (the `(n-1)*pct` rank
  interpolation with the single-sample short-circuit), `filter_week` and
  `default_week_id`;
- `summarize_events` — the `live_only` filter, the per-kind and per-failure-code
  counters, the latency sample set and its p50/p95, the active-day set, the
  `None`-on-empty `success_rate`/`parity_rate`, and the whole
  `gate_shadow_evidence` block including `evidence_scope` scoped to
  `toolchain_tag == current_tag`, the five `checks`, the `p95_latency_ms`
  empty-guard and `qualified = all(checks) and bool(gate_scoped)`;
- `render_weekly_markdown` as an exact string renderer, including the `(none)`
  placeholders, the `(none)` previous tag and the table row spellings.

`load_agentmesh_events` stays in the vault wrapper: the directory globbing and
JSONL line reading are I/O, so the request carries the already-parsed event
objects with their `_source_file`/`_source_line` annotations. Nothing here opens
a file, runs a process or calls Multica, and the crate has no clock, so
`default_week_id` takes the day the caller read.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| `op` | Additional request fields | Result |
| --- | --- | --- |
| `iso_week_id` | `day` (`YYYY-MM-DD`) | the ISO week id string |
| `summarize_events` | `events`, `week_id`, `authority_mode`, `current_tag`, `previous_tag`, `live_only` | the summary document |
| `render_weekly_markdown` | `summary` (object) | the rendered Markdown string |

Field names match the Python arguments and dict keys, so a shadow comparison is
a plain JSON comparison. `week_id: null` and `week_id: ""` both apply no week
filter and are echoed as written, `previous_tag: null` is the empty tag Python
is given, and an absent `live_only` is Python's default `true`. A request that is not an object, an unknown or missing `op`, an
event that is not an object, a field of the wrong type, or a `day`
`date.fromisoformat` rejects returns `{"error": {"kind": "invalid_request",
"message": ...}}` with exit 2.

## The gate

`gate_shadow_evidence` is the sentence the owner reads when deciding a cutover,
so its shape and its note are preserved exactly:

- `live_only` drops `run_source == "fixture"` and `synthetic` events before any
  counter is taken, so a fixture-only ledger reports `run_count: 0` and never a
  qualified gate;
- `evidence_scope` only counts events whose `toolchain_tag` is `current_tag`: a
  previous pin's mismatch stays visible in `mismatch_count` and out of the
  current pin's `observed` block;
- `checks.p95_latency_ms` is `false` when the gate scope has no numeric
  `shadow_latency_ms` sample, rather than passing on an absent value;
- `qualified` is `all(checks) and bool(gate_scoped)`.

`qualification_note` is verbatim: "Never mark time/evidence gates complete from
fixture data alone. live_only filtering excludes run_source=fixture and
synthetic=true."

## Numbers and text

Python's `1` and `1.0` are different JSON values, and `check_parity` compares
them as different, so `p50`, `p95`, `success_rate` and `parity_rate` are floats
even when the value is an integer. The crate enables serde_json's
`float_roundtrip` feature, as the sibling ops crates that port a Python float
do, so a per-package build parses a 17-digit JSON number to the same `f64`
Python reads instead of one ulp away. The renderer spells them the way Python's
f-string does, through `py_float_repr` (`5.0`, `19.5`, `1e-05`), and renders a
missing value as `None`.

## Known boundaries

Deliberate divergences, none of which a real ledger reaches:

- `parse_ts` follows `datetime.fromisoformat` for the shapes a timestamp takes:
  extended or basic calendar dates (`YYYY-MM-DD`, `YYYYMMDD`), ISO week dates
  (`YYYY-Www[-D]`, `YYYYWww[D]`), one separator character of any kind,
  `HH[:MM[:SS]]` and its basic `HHMM[SS]` form, a `.` or `,` fraction (the
  first six digits are kept, as Python's `datetime` keeps them), an optional
  `Z` or `±HH[:MM[:SS[.ffffff]]]` offset under 24 hours, and a written hour of
  24, which rolls the date into the next day. An ordinal date (`YYYY-DDD`) is
  rejected, as `fromisoformat` rejects it.
- `py_repr` renders a multi-key object in this crate's sorted key order, while
  Python follows insertion order, and only escapes the characters Python escapes
  for a string. Only scalars reach a rendered field.
- A nonzero `NaN`/infinite latency cannot arrive through JSON, so the float
  spelling of those values is not part of the contract.
- The rendered text compares byte for byte through the fixtures; the summary
  document's key order is not part of the contract, because `check_parity`
  compares JSON values.

See [fixture regeneration](testdata/README.md) for the Python command behind
every expected file.
