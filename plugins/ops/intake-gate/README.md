# Intake gate

This crate ports the deterministic decisions of `intake-gate.py`: which V2
intake projects have work worth an intake (open) and which do not (closed), which
schedule triggers to disable and give back, and the state that remembers them.
Python remains authoritative until a separate owner decision switches the
controller.

Ported: `repo_name`, `rows`, intake filtering by title prefix, backlog project
selection with pagination, project repo normalisation with the cache TTL,
dependency-PR repo normalisation, the open/closed decision (`why_open`), trigger
`close` and `release`, `safe` error capture and the one-pass `run`. Every
Multica, Autopilot and GitHub call, state-file read and write, the clock and the
command-line `main` stay in the vault.

The library and binary are pure: no file, shell, network, Multica, Git or clock
access. Reads, write outcomes and `now` arrive in the request.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. Unknown ops and
malformed or unscripted fields return `{"error": {"kind": "invalid_request", ...}}`.

| Operation | Request fields | Result |
| --- | --- | --- |
| `repo_name` | `url` | lowercased `owner/repo` or `null` |
| `rows` | `value`, `key` | the object entries of the list (or of `value[key]`) |
| `why_open` | `project_id`, `key`, `backlog` (list or `null`), `repos` (list or `null`), `dependency_repos` (list or `null`), `maintenance` | the open reason string or `null` |
| `filter_intakes` | `cfg`, `now`, `reads.autopilots` | the intake autopilots |
| `backlog_projects` | `cfg`, `now`, `reads.backlog_pages` | `{projects: sorted list or null, calls}` |
| `project_repos` | `project_id`, `cfg`, `now`, `state`, `reads.resources` | `{repos, state, calls}` |
| `dependency_repos` | `owners`, `cfg`, `now`, `reads.dependency_searches` | `{repos: sorted list or null, calls}` |
| `run` | `apply`, `now`, `cfg`, `state`, `maintenance`, `reads`, `triggers`, `trigger_scripts`, `trigger_list_errors` | `{result, state, triggers, calls}` |

### Scripted reads

A scripted read is `{"ok": <what Multica or gh returned>}` or
`{"error": "<message>"}` (Python's `RuntimeError`). `reads` holds:

- `autopilots`: the `autopilot list` response.
- `backlog_pages`: the `issue list` responses in call order.
- `resources`: `project_id` -> `project resource list` response.
- `dependency_searches`: `owner` -> `author` -> `gh search prs` response.

`now` is a timezone-aware ISO 8601 timestamp; the cache entries' `at` are parsed
the same way.

### Scripted trigger writes (`run`)

`triggers` is `autopilot id` -> the trigger objects before the pass (each needs
a string `id`). The crate replays `trigger-update` and the read-back
`trigger-list` against them and returns the final `triggers`. A trigger id in
`trigger_scripts` may carry:

| Key | Effect |
| --- | --- |
| `update_error` | the `--enabled=...` update raises with this message (no state change) |
| `update_applies: false` | the update lands as a no-op, so the read-back shows the old value |
| `readback_error` | the first `trigger-list` after the update raises with this message |
| `readback_missing: true` | the trigger is gone at read-back |
| `readback_cron_expression`, `readback_timezone` | the read-back shows a drifted schedule, which makes the gate send the corrective `--cron` update |
| `cron_update_error` | the corrective `--cron` update raises |

`trigger_list_errors` maps an autopilot id to a message that every
`trigger-list` of it raises.

`calls` is every `api` and `gh` call, in order, as `{"tool", "argv"}` with the
exact argv Python builds.

## Decisions

- Open reasons in order: `backlog_unreadable`, `backlog`, closed for the weekly
  lane (`agentmesh-ops-pi-maintenance-policy::weekly_dependabot`),
  `repo_unreadable`, `dependency_unreadable` (only when the project has repos),
  `dependency_pr`, otherwise closed.
- Only enabled `schedule` triggers are closed, and each is recorded in
  `state.gated` before its update is sent. A trigger whose read-back is not
  exactly disabled is forgotten again; one whose update raised stays remembered.
- `max_changes_per_run` (default 60) is one budget for the whole pass. Only
  updates that did not raise count.
- Errors captured by `safe` are cut at 200 characters (code points).

## Differences from the Python module

- `state.gated` is iterated in sorted key order, not insertion order; the
  fixtures keep both identical. Insert gated Autopilots in sorted order, or sort
  the comparison, in the vault wrapper.
- Timestamps accept the extended ISO 8601 form with an offset. A cache `at`
  without an offset, or in a form this parser does not know, is ignored as
  invalid, which is also what Python does for a naive timestamp.
- A read or trigger the request did not script is an `invalid_request`, where
  Python's fakes would raise `KeyError`.
