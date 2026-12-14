# agentmesh-ops-managed-review-delivery

Read-only Python port of the managed review/merge predicates in
`4_Project/Multica-Agent-Strategy/Scripts/run-managed-review-delivery.py`
(inventory row 53). Python stays the authority; nothing here decides delivery on
its own and the vault still runs the Python controller.

Every function takes evidence the caller already loaded. The port never calls
`gh`, Multica or the filesystem, never writes metadata, never closes an issue and
never merges. `snapshot()`, `request_fix()`, `close_verified()`,
`apply_metadata_with_eviction()`, the run loop and `main()` are out of scope.

Feed one JSON request to the binary on stdin; stdout is one JSON result (or an
ops-kit error document). The `op` names the Python function and every other
field is that function's argument.

| `op` | Request fields | Result |
| --- | --- | --- |
| `checks_reason` | `rollup` | Why the rollup is not a success (`no_checks`, `checks_pending`, `checks_failed`, `checks_unknown`, `no_successful_checks`) or `null` |
| `pr_reason` | `view` (GitHub PR view) | `draft`, `pr_not_open_or_merged`, the checks reason, `github_review_required`, `merge_conflict`, `not_mergeable`, or `null` |
| `repairable_reason` | `reason` | Whether ordinary agent repair may fix it |
| `repo_and_number` | `url`, `owners` | `["owner/name", 7]`, or a failed `pr_outside_owned_repo_allowlist` |
| `repair_child_revision` | `child` | The `managed-review-fix:<id>:<40 hex>` revision, `missing-pr`, or `""` |
| `repair_child_superseded_never_ran` | `child`, `runs`, `current_heads` | Whether a backlog/todo repair targets only superseded revisions |
| `repair_child_superseded_terminal` | `child`, `runs`, `current_heads` | Whether a blocked repair targets only superseded revisions |
| `repair_child_locks_revision` | `child`, `runs`, `current_heads` | Whether this repair child can still change a CURRENT revision |
| `completed_worker` | `runs`, `issue` | Whether the newest native run finished and was not ignored |
| `idle_no_action_repair` | `child`, `runs`, `source` | Whether a proposed non-delivery no-action review is admissible |
| `publication_hold_reason` | `issue`, `head` | The exact-head publication hold, `publication_hold_invalid`, or `null` |
| `review_only` | `issue` | Whether the source grants inspection but never publication |
| `review_publication_reason` | `issue`, `head` | The hold as an independent review sees it |
| `delivery_guard_reason` | `issue`, `prs`, `closing_only`, `published_receipt_guard` | Why delivery must not merge, or `null` |
| `metadata_eviction_plan` | `issue_metadata` (map), `updates` (map) | `{"evict": [...], "keep": [...]}`: the allowlisted advisory keys to drop, in Python's order and only up to the 50-key shortfall; or a failed `metadata_eviction_insufficient` |
| `fit_evidence_to_byte_budget` | `current` (map), `updates` (map), `byte_budget` (default 7936) | `updates` with only `delivery_review_evidence` trimmed to fit, or a failed `review_metadata_byte_capacity_insufficient` |
| `shrink_review_evidence` | `updates` (map), `written` (keys), `exc` | `{"shrunk", "updates", "rewrite_evidence"}`: one halving step after a native 8KB rejection; `shrunk` is `false` below the 240-character floor or for any other error |

`delivery_guard_reason` takes the published-source receipt answers as an input
flag instead of importing that crate: `published_receipt_guard.all_merged` is
`published-source-reconciliation.all_merged(prs)`, and
`published_receipt_guard.guard_reason` is its `guard_reason(issue, prs, ROOT,
STATE_DIR)`. Those checks read a registry receipt file and the append-only
delivery ledger, so the caller supplies them. The receipt key itself is still
read from the issue metadata, exactly as Python reads it, and the guard is
returned unchanged even when it is `null`.

`head` is a SHA string or `null`; a value that is not a 40-character lowercase
hex string can never match a hold, which is what Python's `==` decides.

The metadata decode, the AI-ownership gate and Python's ISO stamp reading come
from `agentmesh-ops-resume-review-repairs` and `agentmesh-ops-kit`. A stamp
spelling that port cannot read fails the caller closed, the same branch Python
takes when `datetime.fromisoformat` raises. Two further divergences are
deliberately fail-closed and unreachable from the fixtures: a non-object check
row is read as an empty row (`checks_unknown`), and `repo_and_number` accepts
only ASCII decimal digits, where Python's `isdigit()` also accepts other Unicode
digits.

The three metadata planners return a plan and never write: the caller deletes
the evicted keys, sets the fitted or halved evidence and re-reads native
metadata, exactly as Python's `apply_metadata_with_eviction()` (still out of
scope) does around them.

Parity fixtures are generated from the Python implementation; see
`testdata/README.md`.
