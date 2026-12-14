"""Generate the parity pairs with the vault Python oracle, never its runner.

Usage, from the repository root (Git Bash):

    python -B plugins/ops/managed-review-delivery/testdata/generate_expected.py "$SCRIPTS_DIR"

`$SCRIPTS_DIR` is the vault's `4_Project/Multica-Agent-Strategy/Scripts`, the
directory that holds `run-managed-review-delivery.py`. The generator imports that
module and calls only the read-only helpers this port covers; nothing runs the
controller's run loop, and no GitHub, Multica, metadata or ledger write happens.

`delivery_guard_reason` imports `published-source-reconciliation` for two
registry/ledger answers. The generator replaces that module with a stub whose
answers come from the request's `published_receipt_guard`, which is exactly the
input flag the Rust port takes, so the real `delivery_guard_reason` body still
decides every branch.

Every identifier, SHA, issue id, run id and URL below is synthetic.
"""
import importlib.util
import json
import sys
from pathlib import Path

# Synthetic evidence. No real SHA, issue, run or account appears here.
HEAD = "a" * 40
OLD = "b" * 40
OTHER = "c" * 40
RUN_ID = "01a14517-8075-73b0-9b54-8fde9f86ae9d"
OTHER_RUN = "01a14517-8075-73b0-9b54-8fde9f86ae9e"
PR_URL = "https://github.com/eiei114/agentmesh/pull/12"
SOURCE_ID = "01a10000-0000-7000-8000-000000000001"
STAMP = "2026-10-16T14:20:00Z"
LATER = "2026-10-16T15:30:00Z"
EVIDENCE = "Measured the focused checks on the canonical base. " * 4
COMPLETED = {"id": RUN_ID, "status": "completed", "created_at": STAMP}

CASES = []


def case(name, op, **fields):
    CASES.append((name, {"op": op, **fields}))


def child(**metadata):
    return {"id": "01a10000-0000-7000-8000-0000000000c1", "status": "in_review",
            "metadata": {"work_owner": "ai", **metadata}}


def fix_key(revision):
    return "managed-review-fix:" + SOURCE_ID + ":" + revision


def run(status="completed", **fields):
    return {"status": status, **fields}


# --- checks_reason: test-daily-delivery.py
# test_pending_unknown_and_bot_only_checks_are_not_success.
case("checks-empty", "checks_reason", rollup=[])
case("checks-not-a-list", "checks_reason", rollup={"rollup": []})
case("checks-success", "checks_reason",
     rollup=[{"name": "CI", "status": "COMPLETED", "conclusion": "SUCCESS"}])
case("checks-coderabbit-only", "checks_reason",
     rollup=[{"name": "CodeRabbit", "status": "COMPLETED", "conclusion": "SUCCESS"}])
case("checks-pending-status", "checks_reason", rollup=[{"name": "CI", "status": "IN_PROGRESS"}])
case("checks-pending-conclusion", "checks_reason", rollup=[{"context": "CodeRabbit", "state": "PENDING"}])
case("checks-failed", "checks_reason",
     rollup=[{"name": "CI", "status": "COMPLETED", "conclusion": "FAILURE"}])
case("checks-unknown-conclusion", "checks_reason",
     rollup=[{"name": "CI", "status": "COMPLETED", "conclusion": "MYSTERY"}])
case("checks-neutral-and-skipped", "checks_reason",
     rollup=[{"name": "lint", "status": "COMPLETED", "conclusion": "SKIPPED"},
             {"context": "CI", "state": "SUCCESS"}])

# --- pr_reason: test-daily-delivery.py test_github_requested_changes_are_not_bypassed,
# plus the draft/closed/conflict/merge-state branches of the function itself.
CLEAN = {"state": "OPEN", "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
         "statusCheckRollup": [{"context": "CI", "state": "SUCCESS"}]}
case("pr-draft", "pr_reason", view={**CLEAN, "isDraft": True})
case("pr-closed", "pr_reason", view={**CLEAN, "state": "CLOSED"})
case("pr-conflicting", "pr_reason", view={**CLEAN, "mergeable": "CONFLICTING"})
case("pr-dirty-merge-state", "pr_reason",
     view={**CLEAN, "mergeable": "UNKNOWN", "mergeStateStatus": "DIRTY"})
case("pr-blocked-head", "pr_reason", view={**CLEAN, "mergeStateStatus": "BLOCKED"})
case("pr-unknown-merge-state", "pr_reason", view={**CLEAN, "mergeStateStatus": "UNKNOWN"})
case("pr-review-required", "pr_reason", view={**CLEAN, "reviewDecision": "REVIEW_REQUIRED"})
case("pr-clean", "pr_reason", view=CLEAN)

# --- repairable_reason: every listed reason, the preflight case, an SDK case
# reason and a non-repairable reason.
REPAIRABLE = ["no_linked_pr", "no_checks", "no_successful_checks", "checks_failed",
              "unresolved_review_threads", "merge_conflict", "sdk_smoke_head_mismatch",
              "sdk_report_unavailable", "sdk_report_wrong_versions", "sdk_report_schema_missing",
              "sdk_runtime_errors", "sdk_report_behavior_contract_missing",
              "sdk_report_cases_invalid", "sdk_report_duplicate_cases"]
for reason in REPAIRABLE:
    case("repairable-" + reason.replace("_", "-"), "repairable_reason", reason=reason)
case("repairable-checkout-preflight-unverified", "repairable_reason",
     reason="checkout_preflight_unverified")
case("repairable-sdk-case-unverified", "repairable_reason", reason="sdk_case_unverified:reload_cleanup")
case("repairable-review-required", "repairable_reason", reason="github_review_required")
case("repairable-missing", "repairable_reason", reason=None)

# --- repo_and_number: test-daily-delivery.py test_external_pr_is_not_authorized.
OWNERS = ["eiei114"]
case("repo-owned", "repo_and_number", url="https://github.com/eiei114/pi-example/pull/7", owners=OWNERS)
case("repo-foreign-owner", "repo_and_number", url="https://github.com/other/repo/pull/7", owners=OWNERS)
case("repo-lookalike-host", "repo_and_number", url="https://github.com.evil/repo/pull/7", owners=OWNERS)
case("repo-issues-path", "repo_and_number", url="https://github.com/eiei114/repo/issues/7", owners=OWNERS)
case("repo-non-numeric", "repo_and_number", url="https://github.com/eiei114/repo/pull/seven", owners=OWNERS)
case("repo-http-scheme", "repo_and_number", url="http://github.com/eiei114/repo/pull/7", owners=OWNERS)

# --- repair_child_revision and the dispatch-stall predicates:
# test-delivery-handoff.py test_only_completed_different_revision_repair_releases and
# test_unknown_revision_or_heads_and_protected_children_stay_closed.
case("revision-sha", "repair_child_revision", child=child(dedupe_key=fix_key(HEAD)))
case("revision-missing-pr", "repair_child_revision", child=child(dedupe_key=fix_key("missing-pr")))
case("revision-unknown", "repair_child_revision", child=child(dedupe_key="managed-review-fix:old"))

case("never-ran-superseded", "repair_child_superseded_never_ran",
     child=child(dedupe_key=fix_key(OLD)) | {"status": "backlog"}, runs=[], current_heads=[HEAD])
case("never-ran-executed", "repair_child_superseded_never_ran",
     child=child(dedupe_key=fix_key(OLD)) | {"status": "todo"}, runs=[COMPLETED], current_heads=[HEAD])
case("never-ran-missing-pr", "repair_child_superseded_never_ran",
     child=child(dedupe_key=fix_key("missing-pr")) | {"status": "backlog"}, runs=[], current_heads=[HEAD])

case("terminal-superseded", "repair_child_superseded_terminal",
     child=child(dedupe_key=fix_key(OLD)) | {"status": "blocked"}, runs=[COMPLETED], current_heads=[HEAD])
case("terminal-active-run", "repair_child_superseded_terminal",
     child=child(dedupe_key=fix_key(OLD)) | {"status": "blocked"}, runs=[run("running")],
     current_heads=[HEAD])
case("terminal-current-revision", "repair_child_superseded_terminal",
     child=child(dedupe_key=fix_key(HEAD)) | {"status": "blocked"}, runs=[], current_heads=[HEAD])

# --- repair_child_locks_revision
case("locks-superseded-revision", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(OLD)), runs=[COMPLETED], current_heads=[HEAD])
case("locks-current-revision-unbound", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD)), runs=[COMPLETED], current_heads=[HEAD])
case("locks-artifact-run-unbound", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD), repair_artifact_run_id=OTHER_RUN,
                 repair_artifact_head_sha=HEAD, repair_artifact_url=PR_URL,
                 source_pr_url=PR_URL),
     runs=[COMPLETED], current_heads=[HEAD])
case("locks-missing-artifact-url", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD), repair_artifact_run_id=RUN_ID,
                 repair_artifact_head_sha=HEAD, source_pr_url=PR_URL),
     runs=[COMPLETED], current_heads=[HEAD])
case("locks-missing-pr-bound", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key("missing-pr"), repair_artifact_run_id=RUN_ID,
                 repair_artifact_head_sha=HEAD, repair_artifact_url=PR_URL,
                 source_pr_url=PR_URL),
     runs=[COMPLETED], current_heads=[HEAD])
case("locks-naive-timestamp", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD)),
     runs=[{"id": RUN_ID, "status": "completed", "created_at": "2026-10-16T14:20:00"}],
     current_heads=[HEAD])
case("locks-protected-child", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD), work_owner="human"), runs=[COMPLETED],
     current_heads=[HEAD])
case("locks-not-in-review", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD)) | {"status": "backlog"}, runs=[COMPLETED],
     current_heads=[HEAD])
case("locks-unknown-head", "repair_child_locks_revision",
     child=child(dedupe_key=fix_key(HEAD)), runs=[COMPLETED], current_heads=["unknown"])

# --- completed_worker
case("worker-completed", "completed_worker", runs=[COMPLETED], issue=None)
case("worker-running", "completed_worker", runs=[run("running", created_at=STAMP)], issue=None)
case("worker-latest-failed", "completed_worker",
     runs=[COMPLETED, {"id": OTHER_RUN, "status": "failed", "started_at": LATER}], issue=None)
case("worker-ignored-latest", "completed_worker", runs=[COMPLETED],
     issue={"metadata": {"todo_runner_ignore_terminal_run_id": RUN_ID}})
case("worker-empty", "completed_worker", runs=[], issue=None)

# --- idle_no_action_repair: test-delivery-handoff.py
# test_completed_missing_pr_child_can_admit_independent_no_action_review_only.
IDLE_SOURCE = {"id": SOURCE_ID, "status": "in_review", "metadata": {
    "work_owner": "ai", "handoff_no_action_candidate": True,
    "handoff_no_action_head_sha": HEAD, "handoff_no_action_evidence": EVIDENCE}}
IDLE_CHILD = child(dedupe_key=fix_key("missing-pr"), source_pr_url="")
case("idle-admit", "idle_no_action_repair", child=IDLE_CHILD, runs=[COMPLETED], source=IDLE_SOURCE)
case("idle-not-a-candidate", "idle_no_action_repair", child=IDLE_CHILD, runs=[COMPLETED],
     source={"id": SOURCE_ID, "metadata": {**IDLE_SOURCE["metadata"],
                                           "handoff_no_action_candidate": False}})
case("idle-short-evidence", "idle_no_action_repair", child=IDLE_CHILD, runs=[COMPLETED],
     source={"id": SOURCE_ID, "metadata": {**IDLE_SOURCE["metadata"],
                                           "handoff_no_action_evidence": "short"}})
case("idle-not-completed", "idle_no_action_repair", child=IDLE_CHILD,
     runs=[{"id": RUN_ID, "status": "failed", "created_at": STAMP}], source=IDLE_SOURCE)

# --- publication_hold_reason and the review-only permission.
case("hold-invalid", "publication_hold_reason", issue={"metadata": {"delivery_publication_hold_head": True}},
     head=HEAD)
case("hold-active", "publication_hold_reason",
     issue={"metadata": {"delivery_publication_hold_head": HEAD}}, head=HEAD)
case("hold-other-head", "publication_hold_reason",
     issue={"metadata": {"delivery_publication_hold_head": OLD}}, head=HEAD)
case("hold-absent", "publication_hold_reason", issue={"metadata": {}}, head=HEAD)
case("review-only-true", "review_only", issue={"metadata": {"delivery_review_only": True}})
case("review-only-packed-text", "review_only", issue={"metadata": {"delivery_review_only": "true"}})
case("review-only-false", "review_only", issue={"metadata": {"delivery_review_only": False}})
case("review-publication-review-only", "review_publication_reason",
     issue={"metadata": {"delivery_review_only": True, "delivery_publication_hold_head": HEAD}}, head=HEAD)
case("review-publication-hold", "review_publication_reason",
     issue={"metadata": {"delivery_publication_hold_head": HEAD}}, head=HEAD)
case("review-publication-invalid-hold", "review_publication_reason",
     issue={"metadata": {"delivery_review_only": True, "delivery_publication_hold_head": True}}, head=HEAD)
case("review-publication-none", "review_publication_reason", issue={"metadata": {}}, head=HEAD)

# --- delivery_guard_reason: test-review-only-delivery.py
# test_legacy_hold_and_other_safety_guards_do_not_open.
MERGED_PR = [{"state": "MERGED", "link_state": "merged", "head": HEAD}]
case("guard-review-only", "delivery_guard_reason",
     issue={"metadata": {"delivery_review_only": True}}, prs=[])
case("guard-merge-not-authorized", "delivery_guard_reason",
     issue={"metadata": {"merge_authorized": False}}, prs=[{"head": OTHER}])
case("guard-merge-authorization-invalid", "delivery_guard_reason",
     issue={"metadata": {"merge_authorized": "unknown"}}, prs=[])
case("guard-pr-head-missing", "delivery_guard_reason",
     issue={"metadata": {}}, prs=[{"state": "OPEN"}])
case("guard-exact-head-hold", "delivery_guard_reason",
     issue={"metadata": {"delivery_publication_hold_head": HEAD}}, prs=[{"head": HEAD}])
case("guard-clean", "delivery_guard_reason", issue={"metadata": {}}, prs=[{"head": HEAD}])
case("guard-closing-only-receipt", "delivery_guard_reason",
     issue={"metadata": {"consumed_publication_receipt_sha256": "0" * 64}},
     prs=MERGED_PR, closing_only=True,
     published_receipt_guard={"all_merged": True,
                              "guard_reason": "consumed_publication_quality_unverified"})
case("guard-closing-only-no-flag", "delivery_guard_reason",
     issue={"metadata": {"consumed_publication_receipt_sha256": "0" * 64}},
     prs=MERGED_PR, closing_only=True)
case("guard-closing-only-review-only", "delivery_guard_reason",
     issue={"metadata": {"delivery_review_only": True}}, prs=MERGED_PR, closing_only=True,
     published_receipt_guard={"all_merged": True, "guard_reason": None})

# --- metadata byte-budget planners: test-review-metadata-writeback.py and
# test-review-queue-dedupe.py. The write the Python tests observe is replaced by
# the plan the crate returns; `apply_metadata_with_eviction` itself is not called.
FINDING = "Existing independently recorded current-HEAD findings; no new approval."
BASE_KEYS = {"work_owner": "ai", "pr_url": PR_URL, "pr_head_sha": HEAD}


def unknown_keys(count):
    return {f"unknown_{i}": f"keep-{i}" for i in range(count)}


# test_advisory_context_yields_to_authoritative_verdict_at_the_key_limit: 48
# provenance keys, the two verdict keys still absent. They fit, nothing is evicted.
case("evict-verdict-keys-fit-at-48", "metadata_eviction_plan",
     issue_metadata={f"existing_{i}": "keep" for i in range(48)},
     updates={"delivery_review_heads": {HEAD: "approved"}, "delivery_review_evidence": FINDING})
# QMD shape: 50 keys with one advisory key; the repair count needs one slot.
case("evict-one-advisory-for-repair-count", "metadata_eviction_plan",
     issue_metadata={**BASE_KEYS, "feedback_last_summary": "advisory", **unknown_keys(46)},
     updates={"delivery_repair_count": 1})
# test_no_allowlisted_room_fails_before_any_write.
case("evict-no-allowlisted-room-fails-closed", "metadata_eviction_plan",
     issue_metadata={**BASE_KEYS, **unknown_keys(44), **{f"extra_{i}": "keep" for i in range(3)}},
     updates={"delivery_review_evidence": FINDING})
# Eviction follows the allowlist order and only up to the exact shortfall.
case("evict-allowlist-order-and-exact-shortfall", "metadata_eviction_plan",
     issue_metadata={"delivery_review_contexts": "x", "promoted_by": "x",
                     "review_slot_reserved_at": "x", "feedback_last_summary": "x",
                     **unknown_keys(46)},
     updates={"new_a": 1, "new_b": 2, "new_c": 3})
# A key the update itself writes is never a victim.
case("evict-skips-key-in-updates", "metadata_eviction_plan",
     issue_metadata={"promoted_by": "x", "promotion_reason": "x", **unknown_keys(48)},
     updates={"promoted_by": "new", "new_a": 1})
case("evict-existing-update-key-needs-no-room", "metadata_eviction_plan",
     issue_metadata=unknown_keys(50), updates={"unknown_3": "changed"})

# test_small_evidence_is_written_unchanged.
case("fit-small-evidence-unchanged", "fit_evidence_to_byte_budget",
     current={"work_owner": "ai"},
     updates={"delivery_review_heads": {HEAD: "approved"}, "delivery_review_evidence": FINDING * 3})
# test_large_map_trims_only_evidence_to_fit_native_8kb (multibyte text).
case("fit-large-map-trims-only-evidence", "fit_evidence_to_byte_budget",
     current={"next_owner_action": "既存の長い注記" * 300},
     updates={"delivery_review_heads": {HEAD: "approved"}, "delivery_review_evidence": "証拠" * 3000})
# test_no_room_for_meaningful_evidence_fails_closed.
case("fit-no-room-fails-closed", "fit_evidence_to_byte_budget",
     current={"next_owner_action": "x" * 7900}, updates={"delivery_review_evidence": "y" * 1000})
case("fit-ascii-trim-to-explicit-budget", "fit_evidence_to_byte_budget",
     current={"work_owner": "ai"}, updates={"delivery_review_evidence": "finding " * 500},
     byte_budget=1500)
case("fit-update-overrides-current-key", "fit_evidence_to_byte_budget",
     current={"delivery_review_heads": "z" * 600},
     updates={"delivery_review_heads": {HEAD: "approved"}, "delivery_review_evidence": "e" * 400},
     byte_budget=500)
case("fit-no-evidence-key", "fit_evidence_to_byte_budget",
     current={"work_owner": "ai"}, updates={"delivery_repair_count": 1})
case("fit-non-string-evidence", "fit_evidence_to_byte_budget",
     current={"work_owner": "ai"}, updates={"delivery_review_evidence": ["not", "text"]})

# test_native_8kb_rejection_halves_evidence_and_keeps_the_verdict.
NATIVE_8KB = "Invalid request: metadata exceeds the 8KB size limit"
VERDICT = {HEAD: "changes_requested"}
case("shrink-halves-and-keeps-verdict", "shrink_review_evidence",
     updates={"delivery_review_evidence": "finding " * 500, "delivery_review_heads": VERDICT},
     written=[], exc=NATIVE_8KB)
case("shrink-halves-and-asks-rewrite", "shrink_review_evidence",
     updates={"delivery_review_evidence": "finding " * 500, "delivery_review_heads": VERDICT},
     written=["delivery_review_evidence"], exc=NATIVE_8KB)
case("shrink-halves-multibyte-by-characters", "shrink_review_evidence",
     updates={"delivery_review_evidence": "証拠" * 301}, written=[], exc=NATIVE_8KB)
# test_native_8kb_rejection_with_no_room_left_still_fails: 1000 -> 500 -> 250 ->
# 125, and 125 is under the 240-character floor.
case("shrink-at-floor-halves", "shrink_review_evidence",
     updates={"delivery_review_evidence": "x" * 240}, written=[], exc=NATIVE_8KB)
case("shrink-below-floor-fails-closed", "shrink_review_evidence",
     updates={"delivery_review_evidence": "x" * 239}, written=[], exc=NATIVE_8KB)
case("shrink-already-halved-fails-closed", "shrink_review_evidence",
     updates={"delivery_review_evidence": "x" * 125}, written=[], exc=NATIVE_8KB)
case("shrink-other-error-fails-closed", "shrink_review_evidence",
     updates={"delivery_review_evidence": "x" * 1000}, written=[],
     exc="Invalid request: metadata cannot exceed 50 keys")
case("shrink-without-evidence-fails-closed", "shrink_review_evidence",
     updates={"delivery_review_heads": VERDICT}, written=[], exc=NATIVE_8KB)
case("shrink-non-string-evidence-fails-closed", "shrink_review_evidence",
     updates={"delivery_review_evidence": 12345}, written=[], exc=NATIVE_8KB)


class PublishedStub:
    """The two registry/ledger answers `published-source-reconciliation` gives.

    The real module reads a receipt file and the delivery ledger; the port takes
    those answers as an input flag instead, so the stub answers from the same
    flag instead of importing the crate.
    """

    RECEIPT_KEY = "consumed_publication_receipt_sha256"

    def __init__(self):
        self.guard = None

    def all_merged(self, prs):
        return bool(self.guard and self.guard["all_merged"])

    def guard_reason(self, issue, prs, root, state_dir):
        return (self.guard or {}).get("guard_reason")


def ordered(value):
    """A dict with sorted keys, the order `serde_json` renders."""
    if isinstance(value, dict):
        return {key: ordered(item) for key, item in sorted(value.items())}
    if isinstance(value, list):
        return [ordered(item) for item in value]
    return value


def call(module, op, fields):
    """Call the Python helper; the three planners are wrapped into the plan shape.

    The wrapping adds nothing the helper does not decide: `keep` is the existing
    keys the Python plan does not evict, sorted as `serde_json` renders a map, and `rewrite_evidence` is whether Python's
    `shrink_review_evidence` would have called `set_metadata` again.
    """
    if op == "metadata_eviction_plan":
        metadata = fields["issue_metadata"]
        evicted = module.metadata_eviction_plan({"metadata": metadata}, fields["updates"])
        return {"evict": evicted, "keep": sorted(key for key in metadata if key not in evicted)}
    if op == "fit_evidence_to_byte_budget":
        if "byte_budget" in fields:
            module.METADATA_BYTE_BUDGET = fields["byte_budget"]
        try:
            return module.fit_evidence_to_byte_budget(fields["current"], fields["updates"])
        finally:
            module.METADATA_BYTE_BUDGET = 8192 - 256
    if op == "shrink_review_evidence":
        updates = dict(fields["updates"])
        writes = []
        module.set_metadata = lambda *args: writes.append(args)
        shrunk = module.shrink_review_evidence(
            "cli", "issue", updates, fields["written"], fields["exc"]
        )
        return {"shrunk": shrunk, "updates": updates, "rewrite_evidence": bool(writes)}
    return getattr(module, op)(**fields)


def main():
    scripts = Path(sys.argv[1]).resolve()
    sys.path.insert(0, str(scripts))
    spec = importlib.util.spec_from_file_location(
        "managed_review_delivery_under_test", scripts / "run-managed-review-delivery.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    stub = PublishedStub()
    module._published = stub

    out = Path(__file__).resolve().parent
    for name, request in CASES:
        fields = dict(request)
        op = fields.pop("op")
        if op == "delivery_guard_reason":
            stub.guard = fields.pop("published_receipt_guard", None)
        (out / f"{name}.input.json").write_text(
            json.dumps(ordered(request), ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        try:
            result = ordered(call(module, op, fields))
        except ValueError as error:
            result = {"error": {"kind": "failed", "message": str(error)}}
        (out / f"{name}.expected.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )
    print(f"wrote {len(CASES)} parity cases")


if __name__ == "__main__":
    main()
