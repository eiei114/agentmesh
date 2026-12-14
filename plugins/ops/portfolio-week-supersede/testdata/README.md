# Weekly-portfolio supersede parity fixtures

Every input and every expected file here is generated from the vault
implementation, not authored by hand. From the repository root in Git Bash:

```bash
PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts \
python plugins/ops/portfolio-week-supersede/testdata/regenerate.py
cargo test -p agentmesh-ops-portfolio-week-supersede
```

`regenerate.py` imports five pure functions from `autopilot_common`
(`parse_portfolio_same_scope_key`, `parse_iso_week`, `compare_iso_weeks`,
`portfolio_week_and_scope`, `collect_superseded_weekly_portfolio_actions`), so
no controller, Multica call, git command or vault write runs. Each expected file
is `json.dumps` of that function's return value for the input file's request;
`now` is parsed with `datetime.fromisoformat` and passed as the function's
`now=` keyword, the way the vault wrapper injects `now_jst()`.

Fixtures are synthetic: two scopes (`scope-a`, `scope-b`), weeks and issue IDs
built from them, and `AM-…` identifiers only. No real issue ID, agent name,
vault path or Multica payload appears, and `tests/parity.rs` asserts that.

## Reused Python cases

The suite is `Scripts/test_weekly_portfolio_supersede.py`. Its five cases are
the authority for this slice:

| Python case | What it pins | Cases here |
| --- | --- | --- |
| `test_compare_iso_weeks_orders_weeks` | `-1` / `1` / `0` for earlier, later and equal weeks | `compare-earlier`, `compare-later`, `compare-equal` |
| `test_supersedes_older_todos_when_newer_week_exists` | every `todo` older than the scope's newest week is closed as `done` | `collect-supersedes-older-todos` |
| `test_keeps_latest_week_todo` | the newest week itself is never closed | `collect-keeps-latest-week-todo` |
| `test_does_not_supersede_in_progress_or_in_review` | only `todo`/`backlog` are closed | `collect-ignores-in-progress-and-in-review` |
| `test_scopes_are_independent` | one scope's newest week never closes another scope | `collect-scopes-are-independent` |

The vault cases use their own scope names and `DOT-…` identifiers, which cannot
appear in a fixture. Each one is therefore re-run here over synthetic rows with
the same shape, and the expected file is still Python's own output for that
request.

## What the remaining cases pin

- **The unparseable-week rule**, which a naive `String` comparison would flip:
  `compare-unparseable-left`, `compare-unparseable-right` (a side that does not
  parse is equal, never older) and `collect-unparseable-week-is-not-older`
  (`2026-W3` next to `2026-W32` supersedes nothing; string order would close
  `2026-W3`).
- **Explicit metadata wins over the key**: `week-scope-explicit-wins` carries
  `scheduled_task_scope`/`seed_week` that differ from the `same_scope_key`
  parts; `week-scope-from-key` is the same issue with only the key, which is the
  fallback.
- **Key and week shapes**: `parse-key-trimmed` (the whole key is trimmed),
  `parse-key-other-family` (the family is not checked),
  `parse-key-short-week`, `parse-key-extra-segment`, `parse-key-empty-family`,
  `parse-key-empty-scope`, `parse-key-no-week`, `parse-key-empty`,
  `parse-key-null`, `parse-week-ok`, `parse-week-trimmed`,
  `parse-week-short`, `parse-week-not-a-week`, `parse-week-zero`,
  `compare-year-boundary`.
- **The family gate**: `week-scope-other-family`, `week-scope-no-family`,
  `week-scope-no-week`, `collect-other-family-ignored`.
- **Metadata decoding shared with the autopilot-common crate**:
  `week-scope-packed-metadata` (a JSON string), `week-scope-issue-wrapper` (an
  `{"issue": {...}}` row).
- **The action list**: `collect-backlog-superseded`, `collect-terminal-status-ignored`
  (a `done` issue with a newer week neither is closed nor becomes the latest),
  `collect-issue-key-falls-back-to-id`, `collect-sorts-by-issue-key` (sorted by
  key, not by scope order), `collect-now-is-injected` (`superseded_at` is the
  injected string, fractional seconds included), `collect-empty`.
