"""Generate synthetic fixtures with the original Python reference functions only.

The reference definitions are extracted from `review-queue-common.py` (and the
three pure helpers `parse_dt`, `metadata` and `parse_metadata_value` from
`autopilot_common.py`) and executed in an isolated namespace. No controller code
is imported or run. `now` is always an explicit input, never the wall clock.
"""

import argparse
import ast
import copy
from collections import Counter
from datetime import datetime, timedelta, timezone
import hashlib
import json
import re
from pathlib import Path
from typing import Any


def cases():
    def rows(*overrides):
        return [
            {
                "key": f"SYN-{i}",
                "project": "synthetic-z",
                "role": "source",
                "status": "in_review",
                "reason": None,
                "issue_age_hours": None,
                **fields,
            }
            for i, fields in enumerate(overrides, 1)
        ]

    yield "complete", {"rows": rows(
        {"next_action": "stale-label", "inactivity_hours": 7.0},
        {"project": "synthetic-a", "reason": "unresolved_review_threads", "issue_age_hours": 2.5},
        {"status": "done", "independent_reviewed": True, "issue_age_hours": 0.0},
        {"status": "done", "issue_age_hours": 3.5},
        {"role": "child", "status": "in_review", "reason": "", "key": None},
        {"role": "child", "status": "done", "reason": "merge_conflict"},
        {"issue_age_hours": 1},
        {"project": "synthetic-a", "reason": "unresolved_review_threads"},
        {"role": "child", "reason": "merge_conflict", "issue_age_hours": 12.25},
        {"project": None, "reason": "", "status": None, "independent_reviewed": True},
    )}
    yield "budget", {"complete": True, "deferred": 6, "rows": rows(
        {"role": "child", "reason": "worker_still_active", "deferral_budget": "requests"},
        {"role": "child", "reason": "worker_still_active", "deferral_budget": {}},
        {"role": "child", "reason": "classification_deferred"},
        {"role": "child", "reason": "classification_time_deferred"},
        {"role": "child", "reason": "protected_publication_requires_separation"},
        {"role": "child", "reason": "publication_hold_invalid", "deferral_budget": {"budget": "time"}},
        {"role": "child", "reason": "publication_hold_invalid"},
        {"role": "child", "reason": None, "independent_reviewed": True},
    )}
    yield "errors", {"complete": False, "rows": []}
    yield "errors-and-budget", {"complete": False, "deferred": 2, "rows": rows(*(
        {"reason": reason, "independent_reviewed": True}
        for reason in (
            "review_repair_pending", "repair_worker_not_completed", "review_waiting_for_new_evidence",
            "independent_changes_requested", "no_action_requires_review", "no_linked_pr", "merge_conflict",
            "duplicate_repair_issue", "repair_inventory_incomplete", "two_repairs_exhausted",
            "sdk_example", "completion_example", "checkout_example", "unrecognized_synthetic_reason",
        )
    ))}


NOW = "2026-01-02T12:00:00+09:00"
HEAD = "a" * 40
SHA = "f" * 64


def hours_ago(hours):
    return (datetime.fromisoformat(NOW) - timedelta(hours=hours)).isoformat()


def op(name, **fields):
    return {"op": name, **fields}


def scan_cases():
    # --- input fingerprint (test_input_digest_ignores_approval_bookkeeping_and_check_order) ---
    def inputs():
        return {
            "issue": {"id": "s", "project_id": "p", "description": "actual scope", "metadata": {}},
            "view": {"headRefOid": HEAD, "baseRefOid": "b" * 40,
                     "statusCheckRollup": [{"name": "Windows", "conclusion": "SUCCESS"},
                                           {"name": "Linux", "conclusion": "SUCCESS"}]},
            "runs": [{"id": "run", "status": "completed"}],
            "repairs": [{"id": "child", "run": "repair"}],
        }

    yield "fingerprint-baseline", op("input_fingerprint", **inputs())
    bookkeeping = inputs()
    bookkeeping["issue"]["metadata"]["delivery_review_heads"] = {HEAD: "changes_requested"}
    bookkeeping["issue"]["updated_at"] = "now"
    bookkeeping["view"]["statusCheckRollup"].reverse()
    yield "fingerprint-ignores-bookkeeping-and-check-order", op("input_fingerprint", **bookkeeping)
    # --- reopen review (test_new_head_base_ci_producer_scope_and_actual_receipt_reopen_review) ---
    for name, edit in (
        ("scope", lambda c: c["issue"].update(description="new scope")),
        ("head", lambda c: c["view"].update(headRefOid="c" * 40)),
        ("base", lambda c: c["view"].update(baseRefOid="d" * 40)),
        ("ci", lambda c: c["view"].update(statusCheckRollup=[{"name": "Windows", "conclusion": "FAILURE"}])),
        ("producer", lambda c: c["runs"][0].update(id="fresh")),
        ("receipt", lambda c: c["issue"]["metadata"].update(completion_receipt_bundle_id="actual-seal")),
    ):
        changed = inputs()
        edit(changed)
        yield f"fingerprint-reopens-on-{name}", op("input_fingerprint", **changed)
    packed = inputs()
    packed["issue"]["metadata"] = json.dumps({"sdk_versions": json.dumps({"a": 1})})
    packed["runs"] = [{"id": "old", "started_at": "2026-01-01", "status": "completed"},
                      {"id": "new", "created_at": "2026-01-02", "status": "running", "completed_at": None}]
    packed["repairs"] = [{"id": "b"}, {"id": "a"}]
    yield "fingerprint-packed-metadata-latest-run-sorted-repairs", op("input_fingerprint", **packed)

    # --- rejection dedupe ---
    def rejected(recorded, digest=SHA, verdict="changes_requested"):
        return {"metadata": {"delivery_review_contexts": {
            HEAD: {"input_sha256": digest, "verdict": verdict, "recorded_at": recorded}}}}

    def dedupe(name, issue, fingerprint=SHA, head=HEAD, now=NOW):
        return name, op("rejection_dedupe", issue=issue, head=head, fingerprint=fingerprint, now=now)

    at = NOW
    plus = lambda hours: (datetime.fromisoformat(NOW) + timedelta(hours=hours)).isoformat()
    yield dedupe("dedupe-quiet-within-six-hours", rejected(at), now=plus(5))
    yield dedupe("dedupe-quiet-ends-at-six-hours", rejected(at), now=plus(6))
    yield dedupe("dedupe-unchanged-never-approves", rejected(at))
    yield dedupe("dedupe-new-evidence", rejected(at), fingerprint="e" * 64)
    yield dedupe("dedupe-new-head", rejected(at), head="b" * 40)
    yield dedupe("dedupe-legacy-no-context", {"metadata": {}})
    yield dedupe("dedupe-approved-verdict-not-suppressed", rejected(at, verdict="approved"))
    yield dedupe("dedupe-future-context-is-unknown", rejected(plus(1)))
    yield dedupe("dedupe-forged-digest-is-unknown", rejected(at, digest="bad"))
    yield dedupe("dedupe-contexts-not-a-dict", {"metadata": {"delivery_review_contexts": True}})
    yield dedupe("dedupe-context-row-not-a-dict", {"metadata": {"delivery_review_contexts": {HEAD: []}}})
    yield dedupe("dedupe-unparseable-recorded-at", rejected("not-a-time"))
    yield dedupe("dedupe-packed-metadata-with-offset-and-micros", {"metadata": json.dumps(
        {"delivery_review_contexts": json.dumps({HEAD: {
            "input_sha256": SHA, "verdict": "changes_requested", "recorded_at": "2026-01-02T02:30:15.250000Z"}})})},
        now="2026-01-02T12:30:00+09:00")

    # --- scan request estimate ---
    heads = lambda n: [{"url": f"https://example.invalid/pr/{i}", "head": HEAD} for i in range(n)]
    yield "estimate-requests", op("estimate_scan_requests", rows=[
        {"issue": "a", "pr_heads": heads(1)},
        {"issue": "b", "pr_heads": []},
        {"issue": "c", "role": "child", "pr_heads": heads(2)},
        {"issue": "d", "reason": "unresolved_review_threads", "pr_heads": heads(1)},
        {"issue": "e", "role": "child", "reason": "unresolved_review_threads", "pr_heads": None},
    ])
    yield "estimate-requests-in-scope-pass-is-deterministic", op(
        "estimate_scan_requests", rows=[{"issue": "a", "pr_heads": heads(1)}], budget=5)
    yield "estimate-requests-over-budget", op(
        "estimate_scan_requests", rows=[{"issue": "a", "pr_heads": heads(1)}], budget=4)

    # --- decay (test_scan_usage_decays_and_shrinks_before_the_retry) ---
    fresh = {"usage": 32.0, "at": NOW}
    for name, entry in (
        ("fresh", fresh),
        ("six-hours-halves", {"usage": 32.0, "at": hours_ago(6)}),
        ("twelve-hours-quarters", {"usage": 32.0, "at": hours_ago(12)}),
        ("malformed-time-is-not-decayed", {"usage": 32, "at": "not-a-time"}),
        ("future-time-is-not-decayed", {"usage": 32.0, "at": hours_ago(-6)}),
        ("absent-entry", None),
        ("non-numeric-usage", {"usage": "bad"}),
        ("missing-usage", {"at": NOW}),
        ("negative-usage", {"usage": -5, "at": NOW}),
        ("string-usage", {"usage": " 12.5 ", "at": NOW}),
        ("boolean-usage", {"usage": True, "at": NOW}),
        ("nan-usage", {"usage": "nan", "at": NOW}),
        ("infinite-usage-is-capped", {"usage": "inf", "at": NOW}),
        # test_scan_budget_ledger_is_bounded_input
        ("ledger-is-bounded-input", {"usage": 768.0 * 10, "at": NOW}),
        ("ledger-bound-then-decay", {"usage": 768.0 * 10, "at": hours_ago(6)}),
    ):
        yield f"decay-{name}", op("decayed_usage", entry=entry, now=NOW)

    # --- staleness for rotation ---
    for name, entry in (
        ("never-scanned", None),
        ("not-an-entry", []),
        ("six-hours", {"usage": 1, "at": hours_ago(6)}),
        ("same-instant-is-never", {"usage": 1, "at": NOW}),
        ("malformed-time-is-never", {"usage": 1, "at": "nope"}),
    ):
        yield f"last-scan-age-{name}", op("last_scan_age_hours", entry=entry, now=NOW)

    # --- ledger recording ---
    yield "record-first-scan", op("record_scan_usage", ledger={}, source="a", cost=8, now=NOW)
    yield "record-second-scan-adds-without-decay", op(
        "record_scan_usage", ledger={"a": {"usage": 8.0, "at": NOW, "scans": 1}, "keep": {"usage": 1.0}},
        source="a", cost=8, now=NOW)
    yield "record-decays-before-charging", op(
        "record_scan_usage", ledger={"a": {"usage": 32.0, "at": hours_ago(6), "scans": 3}},
        source="a", cost=4, now=NOW)
    yield "record-malformed-history-is-neutral", op(
        "record_scan_usage", ledger={"a": {"usage": "bad", "at": "x", "scans": "many"}}, source="a", cost=2, now=NOW)
    yield "record-non-dict-entry-is-replaced", op("record_scan_usage", ledger={"a": 5}, source="a", cost=2, now=NOW)
    yield "record-micros-and-offset-clock", op(
        "record_scan_usage", ledger={}, source="a", cost=1, now="2026-01-02T03:00:00.123456Z")
    # test_a_deferred_source_is_not_charged_for_work_it_did_not_receive
    yield "record-deferred-source-is-not-charged", op(
        "record_scan_usage", ledger={"starved": {"usage": 300.0, "at": NOW, "scans": 40}},
        source="starved", cost=8, now=NOW, charged=False)

    # --- queue_row ---
    created = hours_ago(50)
    issue = {"id": "s", "identifier": "SYN-1", "project_id": "p", "status": "in_review", "created_at": created,
             "last_activity_at": hours_ago(3.456), "metadata": {"source_issue_id": "parent", "sdk_wave_id": "w"}}
    prs = [{"url": "https://example.invalid/pr/1", "head": HEAD, "independent_reviewed": True},
           {"url": "https://example.invalid/pr/2", "head": "b" * 40, "independent_reviewed": 1}]
    yield "queue-row-reviewed-sdk-source", op("queue_row", issue=issue, snap={"reason": None, "prs": prs}, now=NOW)
    yield "queue-row-one-unreviewed-pr", op("queue_row", issue=issue, snap={
        "reason": "unresolved_review_threads", "prs": prs[:1] + [{"url": "u", "head": "h"}]}, now=NOW)
    yield "queue-row-child-deferred", op("queue_row", issue={**issue, "metadata": {"sdk_wave_id": "w", "sdk_baseline_issue_id": "base"}},
        snap={"reason": "classification_deferred", "artifact_contract": "parent_pr", "prs": [],
              "deferral_budget": "review_scan_request_budget_exhausted"}, now=NOW)
    # test_missing_future_age_unknown_and_queue_counts_are_not_deliveries
    yield "queue-row-future-and-missing-age", op("queue_row", issue={
        "id": "s", "identifier": "SYN-2", "project_id": "p", "status": "in_review",
        "created_at": hours_ago(-1), "metadata": {}}, snap={"reason": "no_linked_pr", "prs": []}, now=NOW)

    # --- ordered queue ---
    def qrow(key, reason=None, reviewed=False, sdk=False, age=1, role="source"):
        return {"issue": key, "key": key, "project": "p", "status": "in_review", "role": role, "reason": reason,
                "independent_reviewed": reviewed, "sdk_baseline": sdk, "issue_age_hours": age}

    def stamp(usage, scans, hours=0):
        return {"usage": usage, "at": hours_ago(hours), "scans": scans}

    # test_rescan_rotation_retries_the_least_scanned_source_first
    yield "order-rescan-rotation-least-scanned-first", op(
        "ordered_queue", rows=[qrow("heavy", age=50), qrow("light", age=50)], now=NOW,
        ledger={"heavy": stamp(50, 4), "light": stamp(1, 1)})
    yield "order-rescan-rotation-empty-ledger-keeps-input-order", op(
        "ordered_queue", rows=[qrow("heavy", age=50), qrow("light", age=50)], ledger={}, now=NOW)
    # test_a_deferred_source_is_not_charged_for_work_it_did_not_receive
    yield "order-deferred-source-is-not-stranded", op(
        "ordered_queue", rows=[qrow("fresh"), qrow("starved")], now=NOW, ledger={"starved": stamp(300.0, 40)})
    yield "order-never-scanned-before-scanned", op(
        "ordered_queue", rows=[qrow("served", age=50), qrow("new", age=50)], now=NOW, ledger={"served": stamp(0, 1, 2)})
    yield "order-staleness-before-decayed-usage", op(
        "ordered_queue", rows=[qrow("recent", age=50), qrow("stale", age=50)], now=NOW,
        ledger={"recent": stamp(1, 1, 1), "stale": stamp(500, 9, 30)})
    yield "order-delivery-first-sdk-early-aged-review-reserved-children-last", op(
        "ordered_queue", now=NOW, rows=[
            qrow("child", age=1000, role="child"), qrow("sdk1", sdk=True), qrow("sdk2", sdk=True),
            qrow("aged", age=100), qrow("blocked", reason="protected_publication_requires_separation"),
            qrow("ready", reviewed=True)])
    yield "order-old-ready-delivery-is-not-starved", op(
        "ordered_queue", now=NOW, rows=[qrow("fresh_review", age=1), qrow("old_ready", reviewed=True, age=200)])
    yield "order-scan-burden-only-breaks-ties-inside-an-age-bucket", op(
        "ordered_queue", now=NOW, rows=[qrow("busy_old", age=100), qrow("idle_new", age=1)],
        ledger={"busy_old": stamp(90, 1), "idle_new": stamp(0, 1)})
    yield "order-scan-burden-ties-within-bucket", op(
        "ordered_queue", now=NOW, rows=[qrow("spent", age=50), qrow("unspent", age=50)],
        ledger={"spent": stamp(90, 1), "unspent": stamp(0, 1)})
    yield "order-reason-classes-and-empty-reason", op(
        "ordered_queue", now=NOW, rows=[
            qrow("empty", reason=""), qrow("threads", reason="unresolved_review_threads", age=30),
            qrow("changes", reason="independent_changes_requested", age=70), qrow("other", reason="merge_conflict"),
            qrow("noaction", reason="no_action_requires_review", age=None)])
    yield "order-aged-reservation-oldest-takes-second-slot", op(
        "ordered_queue", now=NOW, rows=[qrow("a", age=60), qrow("b", age=60.5), qrow("c", age=1), qrow("d", age=1), qrow("e", age=49)])


def extract(path, functions=(), assigns=()):
    source = ast.parse(path.read_text(encoding="utf-8"))
    nodes = []
    for name in functions:
        found = [n for n in source.body if isinstance(n, ast.FunctionDef) and n.name == name]
        if len(found) != 1:
            raise SystemExit(f"{path.name} must define {name}")
        nodes.append(found[0])
    for name in assigns:
        found = [n for n in source.body if isinstance(n, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == name for t in n.targets)]
        if len(found) != 1:
            raise SystemExit(f"{path.name} must assign {name}")
        nodes.append(found[0])
    return nodes


def reference(reference_path):
    namespace = {"Counter": Counter, "copy": copy, "hashlib": hashlib, "json": json, "re": re, "Any": Any,
                 "datetime": datetime, "timedelta": timedelta,
                 "JST": timezone(timedelta(hours=9))}
    exec("from __future__ import annotations", namespace)
    common = reference_path.with_name("autopilot_common.py")
    helpers = extract(common, ("parse_metadata_value", "metadata", "parse_dt"))
    exec(compile(ast.Module(body=helpers, type_ignores=[]), common.name, "exec"), namespace)
    nodes = extract(
        reference_path,
        ("digest", "input_fingerprint", "rejection_dedupe", "age_hours", "next_action", "queue_row",
         "estimate_scan_requests", "decayed_usage", "last_scan_age_hours", "record_scan_usage", "ordered_queue",
         "queue_summary"),
        ("REVIEW_RETRY", "SCAN_BUDGET_DECAY_HOURS", "SCAN_ENTRY_USAGE_CAP", "SCAN_REQUEST_BUDGET"),
    )
    exec(compile(ast.Module(body=nodes, type_ignores=[]), reference_path.name, "exec"), namespace)
    return namespace


def run_op(ns, request):
    """Evaluate one scan-budget request with the original Python functions."""
    request = copy.deepcopy(request)
    name = request["op"]
    now = ns["parse_dt"](request["now"]) if "now" in request else None
    ns["now_jst"] = lambda: now  # ordered_queue reads the clock; here it is the request's `now`.
    if name == "input_fingerprint":
        return {"fingerprint": ns["input_fingerprint"](request["issue"], request["view"], request["runs"], request["repairs"])}
    if name == "rejection_dedupe":
        return ns["rejection_dedupe"](request["issue"], request["head"], request["fingerprint"], now)
    if name == "estimate_scan_requests":
        costs = [ns["estimate_scan_requests"](row) for row in request["rows"]]
        budget = request.get("budget") or ns["SCAN_REQUEST_BUDGET"]
        return {"costs": costs, "total": sum(costs), "budget": budget, "within_budget": sum(costs) <= budget}
    if name == "decayed_usage":
        return {"usage": ns["decayed_usage"](request["entry"], now)}
    if name == "last_scan_age_hours":
        hours = ns["last_scan_age_hours"](request["entry"], now)
        never = hours == float("inf")
        return {"hours": None if never else hours, "never_scanned": never}
    if name == "record_scan_usage":
        ledger = request["ledger"]
        # A deferred source did not receive the work: the caller never records it.
        if request.get("charged", True):
            ns["record_scan_usage"](ledger, request["source"], request["cost"], now)
        return ledger
    if name == "queue_row":
        return ns["queue_row"](request["issue"], request["snap"], now)
    if name == "ordered_queue":
        pairs = [({}, {}, row) for row in request["rows"]]
        return [pair[2] for pair in ns["ordered_queue"](pairs, request.get("ledger"))]
    raise SystemExit(f"unknown op {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="path to vault review-queue-common.py")
    args = parser.parse_args()
    namespace = reference(args.reference)

    directory = Path(__file__).resolve().parent

    def write(name, request, result):
        (directory / f"{name}.input.json").write_bytes((json.dumps(request, indent=2) + "\n").encode("utf-8"))
        (directory / f"{name}.expected.json").write_bytes((json.dumps(result, indent=2) + "\n").encode("utf-8"))

    for name, request in cases():
        serialized = copy.deepcopy(request)  # queue_summary annotates the original rows.
        result = namespace["queue_summary"](**request)
        write(name, serialized, result)
    for name, request in scan_cases():
        write(name, request, run_op(namespace, request))


if __name__ == "__main__":
    main()
