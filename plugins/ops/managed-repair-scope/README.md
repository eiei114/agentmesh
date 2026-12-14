# Managed-repair scope blockers

This crate ports the deterministic group of `autopilot_common.py` that decides
whether a managed repair may be promoted, assigned or started while another
issue holds the same scope: `issue_signatures`, `parse_pr_url`,
`_same_pr_url`, `worker_runs_completed` and `managed_repair_scope_blockers`. It
is offline and read-only: it does not call Multica, run git, read a file or read
the clock, and it does not replace the Python caller.

The stdio binary reads one JSON object with `op` and the named arguments below,
and writes the operation's JSON result directly. For example
`{"op":"parse_pr_url","url":"https://github.com/x/y/pull/7"}` returns
`["x","y",7]`.

| `op` | Arguments | Result |
| --- | --- | --- |
| `issue_signatures` | `issue` | `same_scope_key:<key>`, otherwise `family_scope:<family>::<scope>`, then `source_issue_id:<id>`, then `pr_url:<trimmed>`. |
| `parse_pr_url` | `url` | `[owner, name, number]` for the first `github.com/…/…/pull/<digits>` in the text, else `null`. |
| `same_pr_url` | `a`, `b` | Whether the two PR URLs name the same pull request after canonicalizing a renamed repository. |
| `worker_runs_completed` | `raw` | Whether the worker's latest run completed. |
| `managed_repair_scope_blockers` | `issue`, `active_issues`, `completed` | The rows that block, in input order. |

`completed` replaces the Python callback: it maps an issue `identifier` (else
`id`) to whether that issue's runs completed. An entry the map does not carry
reads as `false`, which is what Python's `worker_runs_completed` returns for an
empty or unreadable payload — an unknown worker keeps the lock.

`managed_repair_apply_scope_reason` is **not** ported. It is the I/O shell that
pages `todo`/`in_progress`/`in_review` and calls `issue runs` through a
`runner`; the request carries the rows and answers it would have produced, and
its three outcomes stay with the caller: a non-empty `blockers` result is
`current_same_scope_active`, an incomplete inventory is
`current_scope_inventory_incomplete`, and an exception is
`current_scope_lookup_failed`.

## The exemption is the contract

A completed parent-PR repair is a review waiter, not a live writer, so exactly
two cases are exempt once the repair itself is eligible:

- the parent issue itself, `in_review`, on the same project and PR, with a
  completed worker run; and
- a **distinct** revision of the same source and PR — a different `dedupe_key`
  under the same `managed-review-fix:<source>:` prefix — with a completed run.

Everything else that shares a signature blocks. This is never a
`protected`-only filter: `blockers-protected-*` pins the flags, and
`blockers-two-blockers-in-order` / `blockers-exempt-then-blocker` pin that the
result keeps input order and still contains a non-exempt collision. Narrowing
or widening the exemption changes how many repairs run at once, so any
divergence from the parity fixtures is a bug in the port, not a tuning knob.

## Reused crates

The metadata helpers (`metadata`, `parse_metadata_value`) stay in
`agentmesh-ops-autopilot-common`, and the rename/case rules of
`_same_pr_url` stay in `agentmesh-ops-repo-identity`, which already ports
`repo_identity.canonical_github_url`. This crate calls both instead of copying
them, so neither crate changes and the two spellings cannot drift apart.

## Boundaries

Python stays the authority. Where the port cannot reproduce it exactly it says
so instead of approximating:

- **`str()` is scalar-only.** Python formats `same_scope_key`, `family`,
  `scope`, `source_issue_id`, `pr_url`, `dedupe_key`, `source_pr_url`, the eight
  protected flags and a run's `started_at`/`created_at` with `str()`. The port
  accepts a string, number, boolean or null there and rejects a JSON list or
  object with `invalid_request` instead of approximating Python's container
  `repr`.
- **`\d+` reads ASCII digits.** Python's `\d` also matches other Unicode decimal
  digits, which its `int()` then parses; that is out of scope here, the same
  boundary `agentmesh-ops-autopilot-failure-classification` records.
- **A PR number that does not fit `u32` is not a PR URL.** Python's `int()` has
  no such limit. Reporting no match fails closed: an unparseable `source_pr_url`
  makes the repair ineligible, so the lock is retained.
- **A run status that is not a string is not a live status.** Python raises
  `TypeError` when a JSON list or object is tested against the status set; the
  port answers "not one of the live statuses" and then compares the same value
  with `"completed"`, which is `false`.
- **No inventory, no clock, no files.** `active_issues` and `completed` are
  request data; nothing here re-fetches peer state.

The JSON boundary is `serde_json::Value`. See
[fixture regeneration](testdata/README.md) for the generator command and the
Python tests each case reuses.
