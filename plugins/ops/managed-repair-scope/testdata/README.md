# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run the command on its own line (Bash or PowerShell):

```sh
python plugins/ops/managed-repair-scope/testdata/regenerate.py \
  --implementation "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/autopilot_common.py"
cargo test -p agentmesh-ops-managed-repair-scope --test parity
```

The generator imports `autopilot_common.py` by path with `importlib`, so the
module's own directory joins `sys.path` and its `repo_identity` import resolves
to the vault module. No controller, Multica call, git command or release step
runs. Running it twice produces byte-identical files.

Every `*.expected.json` is the Python implementation's own return value for the
matching `*.input.json` request:

| `op` | Expected value |
| --- | --- |
| `issue_signatures` | `issue_signatures(issue)` |
| `parse_pr_url` | `list(parse_pr_url(url))`, or `null` where Python returns `None` |
| `same_pr_url` | `_same_pr_url(a, b)` |
| `worker_runs_completed` | `worker_runs_completed(raw)` |
| `managed_repair_scope_blockers` | `managed_repair_scope_blockers(issue, active_issues, lookup)` — the blocked rows themselves |

## The `completed` lookup

Python's blocker check takes a `completed_lookup` callback that would run
`issue runs`; the port takes a `completed` map. The generator rebuilds the
callback from that same map, and fills the map with `worker_runs_completed` over
synthetic run payloads — so a `blockers-*` case and its `runs-*` sibling are
computed from the same rows instead of a hand-written boolean.

## Cases reused from `test-dispatch-stall-repair.py`

| Python test | Cases here |
| --- | --- |
| `test_completed_older_revision_no_longer_holds_writer_lock` | `blockers-completed-distinct-revision` |
| `test_active_or_failed_or_unknown_worker_retains_lock` | `blockers-running-worker-retains-lock`, `runs-latest-failed`, `runs-empty-list`, `runs-empty-runs-key` |
| `test_old_completed_run_does_not_mask_new_active_run` | `runs-running-after-completed` |
| `test_same_revision_duplicate_still_blocks` | `blockers-same-key-still-blocks` |
| `test_creation_order_is_not_worker_liveness` | `blockers-creation-order-ignored` |
| `test_unrelated_project_pr_owner_and_contract_cannot_use_exception` | `blockers-unrelated-project`, `blockers-peer-not-in-review`, `blockers-member-assignee`, `blockers-different-source-pr`, `blockers-human-work-owner`, `blockers-unrelated-dedupe-key` |
| `test_protected_completed_peer_retains_scope_lock` | `blockers-protected-release-allowed`, `blockers-protected-production-allowed`, `blockers-protected-human-review-required`, `blockers-protected-security-sensitive` |
| `test_ordinary_tasks_never_get_repair_exception` | `blockers-ordinary-task` |
| `test_parent_waiting_for_its_repair_is_not_itself_an_active_writer` | `blockers-parent-waiter`, `blockers-parent-waiter-not-completed`, `blockers-parent-waiter-human-owner`, `blockers-parent-waiter-protected`, `blockers-parent-waiter-other-pr` |
| `test_apply_rechecks_running_peer` | `blockers-running-worker-retains-lock` — the lookup answer that makes the apply shell return `current_same_scope_active` |

`test_apply_incomplete_inventory_fails_closed` and the
`infer_execution_lane_blocker` tests are out of scope: inventory completeness and
the lane classification belong to the I/O shell, not to this crate. They are the
reason `blockers-*` cases carry an already-loaded inventory.

## Cases reused from `test_issue_signatures_scope_precedence.py`

| Python test | Cases here |
| --- | --- |
| `test_weekly_maintenance_uses_same_scope_key_only` | `signatures-same-scope-key-week-32`, `signatures-same-scope-key-week-33`, `signatures-same-scope-key-week-34` |
| `test_weekly_maintenance_weeks_do_not_deadlock_each_other` | the same three cases, re-counted in `tests/parity.rs` |
| `test_same_scope_key_still_blocks_duplicates` | `signatures-packed-metadata` |
| `test_family_scope_fallback_without_same_scope_key` | `signatures-family-scope-fallback` |

Each Python test is also ported as a Rust test of the same name in
`tests/parity.rs`, so the pinned values are readable without opening a fixture.

## Synthetic inputs

Every row, issue identifier, project key and URL here is invented:
`synthetic-owner/synthetic-repo`, `synthetic-project`, `synthetic-parent`,
`repair-new` and `repair-old`. The Python tests' `eiei114/demo` links and
`weekly-portfolio-maintenance` scopes are replaced by those names while keeping
the shape each test asserts.

The one exception is the rename pair in `same-pr-url-renamed-repo*`: the
`repo_identity` rename table holds a single entry
(`eiei114/agentmesh-private` → `eiei114/agentmesh`), so pinning "a renamed
repository's old and new URL are the same PR" means using that public repository
slug. It carries no issue ID, agent name, vault path or Multica payload.

## Cases the Python tests imply but do not reach

- `parse-pr-url-*`: the accepted shapes of the URL, including a link embedded in
  prose, no scheme, an ssh remote (no match), `GitHub.com` (no match, the search
  is case-sensitive), `.git` staying inside the name group, a `/tree/…` path
  between the name and `pull/` (no match), `/issues/…` (no match), a missing
  number, and the first of two links winning.
- `same-pr-url-*`: which spellings compare equal. Only the rename does; a
  different number, a trailing slash, a case-changed host and a `.git` suffix
  all differ, and the rename keeps `.git` on both sides.
- `runs-null-runs-key`: a present-but-`null` `runs` is not the same as a missing
  one, so the `items` fallback is not used.
- `runs-non-list-payload`, `runs-empty-object`, `runs-non-object-member`,
  `runs-missing-status`, `runs-status-number`: the shapes that answer `false`
  before any row is compared.
- `runs-items-fallback`, `runs-created-at-fallback`,
  `runs-blank-started-at-falls-back`: the `runs` → `items` and
  `started_at` → `created_at` → `""` fallbacks.
- `runs-tie-keeps-first`: `max` keeps the first of equally-keyed rows.
- `runs-dispatched-blocks`, `runs-in-progress-blocks`: the remaining live
  statuses that answer `false` before the latest row is considered.
- `signatures-full-order`, `signatures-pr-url-only`, `signatures-pr-url-stripped`:
  the append order and Python's `str.strip()` on `pr_url`.
- `signatures-family-without-scope`, `signatures-same-scope-key-empty-string`,
  `signatures-empty`: the fallback needs both parts, and an empty
  `same_scope_key` falls through to `family_scope`.
- `signatures-issue-wrapper`, `signatures-packed-metadata`,
  `signatures-packed-boolean-scope-key`: the `issue` wrapper, packed metadata and
  the `"true"` → `True` decode all come from the shared metadata helper.
- `blockers-unprotected-false-string`, `blockers-protected-string-flag`: the flag
  check is `str(value).lower() == "true"`, so `"TRUE"` protects and `"false"`
  does not.
- `blockers-waiting-on`, `blockers-blocked-reason`: protection from the two
  metadata fields rather than a flag.
- `blockers-no-collision`, `blockers-same-id-skipped`, `blockers-empty-active`:
  rows that never enter the comparison.
- `blockers-issue-member-assignee`, `blockers-source-pr-unparseable`,
  `blockers-dedupe-key-other-source`: the three ways the repair itself fails the
  eligibility gate.
- `blockers-two-blockers-in-order`, `blockers-exempt-then-blocker`: the result
  keeps input order and still reports a non-exempt collision.
