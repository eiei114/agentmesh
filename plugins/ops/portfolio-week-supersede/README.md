# Weekly-portfolio supersede decisions

This crate ports the deterministic supersede half of `autopilot_common.py`
(inventory row 28). `plugins/ops/autopilot-common` already covers the module's
metadata helpers; this slice adds the weekly-portfolio rules that had no Rust
port, and only those:

- `parse_portfolio_same_scope_key` — split `<family>:<scope>:<week>` into its
  three parts, or nothing.
- `parse_iso_week` and `compare_iso_weeks` — `YYYY-Wnn` parsing and ordering.
- `portfolio_week_and_scope` — the scope and week of one weekly-portfolio issue.
- `collect_superseded_weekly_portfolio_actions` — the action list that closes
  last week's leftover issues once a newer week exists.

`apply_supersede_reconcile` and `reconcile_superseded_weekly_portfolio_issues`
do the Multica writes and stay in the vault wrapper. This is a decision core:
nothing here calls Multica or git, reads a file, or mutates an issue, and the
request carries everything the Python function would have read.

The issue metadata is decoded by `agentmesh_ops_autopilot_common::metadata`,
the port of the same helper these functions call, so a packed JSON-string
`metadata` and a nested `{"issue": {...}}` row are read exactly as they are
there.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. `op` names the Python function; the remaining
fields are its arguments, so a shadow comparison against the Python module is a
plain JSON comparison. A tuple is a JSON array, so `parse_iso_week("2026-W32")`
answers `[2026, 32]`.

| `op` | Request fields | Result |
| --- | --- | --- |
| `parse_portfolio_same_scope_key` | `key` | `[family, scope, week]` or `null` |
| `parse_iso_week` | `week` | `[year, week]` or `null` |
| `compare_iso_weeks` | `left`, `right` | `-1`, `0` or `1` |
| `portfolio_week_and_scope` | `issue` | `[scope, week]` or `null` |
| `collect_superseded_weekly_portfolio_actions` | `issues`, `now` | `{"actions": [...]}` |

`issues` is the list of issue rows the controller would have fetched, and `now`
is the observation time the wrapper injects (`now_jst().isoformat()` in the
vault). `now` is required because a clock reading would make the output
untestable, and it is copied into `superseded_at` verbatim, so the caller's
format is preserved.

## Python behaviours that are kept

- `parse_portfolio_same_scope_key` trims the whole key first, then matches it in
  full: family and scope are non-empty and colon-free and the week is
  `YYYY-Wnn`, so a key with four or more segments, an empty part, or a short
  week like `2026-W3` has no match. The family is not checked here — only
  `portfolio_week_and_scope` requires `weekly-portfolio-maintenance`.
- `compare_iso_weeks` is not a string comparison: a side that does not parse
  makes both sides incomparable and returns `0`, so an unparseable week is
  never older and is never superseded. Equal weeks return `0`, otherwise `-1`
  or `1`.
- `portfolio_week_and_scope` requires the family, reads `scheduled_task_scope`
  and `seed_week` first, and lets `same_scope_key` fill in only what is missing.
  Explicit metadata therefore wins over the key's own parts, and an empty
  explicit value is missing.
- `collect_superseded_weekly_portfolio_actions` drops terminal statuses
  (`done`, `completed`, `cancelled`, `canceled`, `closed`, `archived`) before
  grouping, so a finished issue with a newer week never becomes its scope's
  latest and never supersedes the open one. It then groups by scope, and closes
  only a `todo`/`backlog` issue strictly older than its scope's newest week. The
  action list is sorted by `issue_key` with a stable sort, as `list.sort` is.
- An action carries `issue_id`, `issue_key`, `set_status: "done"`,
  `reason: "superseded_by_newer_week"` and the metadata block `superseded_at`,
  `superseded_by_week`, `superseded_reason` with the exact
  `older weekly-portfolio-maintenance week <week> superseded by <latest>`
  wording. `issue_key` falls back to the issue ID when the identifier is empty.

## Known boundaries

- Week digits are ASCII. Python's `\d` also accepts non-ASCII decimal digits; a
  week written with them parses here as no week, which makes it incomparable
  rather than older or newer.
- A metadata value that is an array or an object is an `invalid_request` rather
  than Python's `str()` rendering, which would be a `repr` no real payload
  carries. Scalars agree with Python, except that a float in exponent form
  renders as `1e300` where Python writes `1e+300`; no real metadata value is a
  float.
- An absent key in a request is an `invalid_request`, because Python's own call
  would raise for a missing argument. A present falsy value (`null`, `""`,
  `0`, `false`, an empty list) reads as `""`, which is Python's `str(value or "")`.

See [fixture regeneration](testdata/README.md) for the exact command behind
every input and expected file.
