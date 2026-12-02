# Release-lane drift classification and registry parsing

This crate ports the deterministic core of the vault's `release-lane-drift.py`:
the `## Projects` registry scan, the semver and GitHub `owner/repo` helpers, the
`auto-release.yml` trigger summary, the dispatch entrypoint choice, the
`evaluate` state machine with its reason strings, and the `build_issue_body`
report projection with `DRIFT_STATES` / `PUBLISHABLE_STATES` / `BLOCKED_STATES`.

Python stays the authority for the release lane. This crate only answers what
that script would decide, from facts the caller already collected:

- no npm registry and no GitHub API call;
- no workflow, registry file, local checkout or state file read or written;
- no workflow dispatch, no issue creation, no tagging, no publish;
- every request field is the data the Python function would have loaded.

`evaluate` keeps its `offline` argument for signature parity and ignores it,
exactly as Python does: `collect` reads it, and `collect` is not in this slice.

## Request

One JSON object with a required `operation`. Extra keys are ignored.

| `operation` | Fields | Result |
| --- | --- | --- |
| `parse_semver` | `value` (string or null) | `[major, minor, patch]`, or `null` |
| `clean` | `cell` (string) | the cell without surrounding whitespace and backticks |
| `cells` | `line` (string) | the stripped cells of one table row |
| `extract_github_repo` | `value` (string) | `owner/repo`, or `null` |
| `parse_projects` | `text` (string, the registry file) | the `## Projects` rows as objects |
| `workflow_triggers` | `raw` (string, `auto-release.yml`) | the sorted trigger keys |
| `auto_release_trigger` | `workflow` (string or null) | the trigger summary, `missing` or `none` |
| `dispatch_entrypoint` | `triggers` (string), `workflows` (name to text, `null` when absent) | `{"workflow": ..., "note": ...}` |
| `evaluate` | `report` (collected report object), `offline` (bool, default false) | the report with `state` and `reason` filled |
| `build_issue_body` | `reports` (array of report objects) | the issue body Markdown |
| `state_sets` | — | the three state sets, sorted |

`parse_projects` returns each row as
`{"key", "project_id", "workspace_path", "status", "repo"}` and
`build_issue_body` takes the same objects a caller got from `evaluate` (it never
re-derives a state). `workflows` is what
`read_workflow(repo, name, token)` returned for the entrypoint's two reads:
`"auto-release.yml"` and the request workflow the gate names. A missing key is
the Python `None` for an absent workflow file.

A request that does not match the shape above is `invalid_request` with the
kit's exit code 2 and no side effect.

## Decisions

`evaluate` keeps Python's precedence exactly: a non-empty `errors` list is
`unavailable` (the reasons joined with `"; "`, so `offline` never changes a
verdict), then a non-stable-semver `main_version` is `invalid_version`, then the
`auto-release.yml` trigger summary (`missing`/`none` is `no_release_workflow`, a
`push` anywhere in the comma-separated list is `push_trigger`), then an empty
`dispatch_workflow` is `not_dispatchable` with the collected note (or the
default note). Only after those gates does it compare versions:
`main > npm` is `ahead_of_npm` with the tag sentence only when no tag is known or
`main > tag`; `main < npm` is `npm_ahead`; `main == npm` then reports
`missing_tag`, `stale_tag`, `tag_ahead` or `in_sync` in that tag order.

`dispatch_entrypoint` mirrors the Python gate: a `workflow_dispatch` trigger
dispatches `auto-release.yml` directly; a `workflow_run` trigger reads the
request workflow name out of the gate workflow (quoted flow list, then YAML
block list), slugifies it (`[^a-z0-9]+` to `-`, trimmed) and requires that
request workflow to exist and be dispatchable; anything else is not reachable
from `workflow_dispatch`.

`build_issue_body` sorts the ready table by `(state, key)` and the blocked and
other tables by `key`, keeps the report order for the in-sync and not-evaluated
sections, and emits Python's `or "none"` and `str(None)` spellings.

`parse_projects` resolves a repeated column name the way Python's
`dict(zip(header, row))` does: the last matching column in the row wins, so a
registry section that names `project_key` or `repo/workspace` twice reads the
same value in both implementations.

## Ported differences

Python stays authoritative; these input shapes are out of scope rather than
reinterpreted:

- `parse_semver` accepts ASCII digits. Python's `\d` also accepts other Unicode
  decimal digits, and its integers are unbounded, so a value above `u64::MAX`
  is `null` here.
- `str.strip()` uses Python's whitespace set (Unicode `White_Space` plus
  `U+001C`-`U+001F`), so a cell padded with `U+001C` is cleaned the same way.
- Report objects are type-checked: a non-string `state`, `reason`,
  `auto_release_trigger`, `dispatch_note`, version or `errors` entry is
  `invalid_request` instead of being printed as Python would print it.
