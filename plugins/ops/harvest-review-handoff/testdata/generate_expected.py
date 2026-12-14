"""Regenerate expected JSON by calling only the vault module's pure functions."""

import importlib.util
import json
import sys
from pathlib import Path


def assess(oracle, issue, evidence):
    """Mirror the evidence branching of `discover` around the real oracle.

    `fetch_pr_handoff_evidence` is replaced by the request's `evidence`; the
    branches below are copied from `discover` and only `assess_handoff` itself
    is called from the module.
    """
    key = issue.get("identifier")
    if not evidence.get("inspected"):
        reason = str(evidence.get("unavailable_reason") or "pr_handoff_evidence_unavailable")
        return {
            "outcome": "skipped",
            "warning": {
                "code": reason,
                "issue_key": key,
                "message": "PR URL is required to verify live HEAD and PR body",
            },
            "skipped": {"issue_key": key, "reason": "pr_handoff_evidence_unavailable"},
        }
    live = str(evidence.get("head_ref_oid") or "").strip()
    if not live:
        return {
            "outcome": "skipped",
            "warning": {
                "code": "pr_head_sha_unavailable",
                "issue_key": key,
                "message": "gh pr view returned no headRefOid",
            },
            "skipped": {"issue_key": key, "reason": "pr_head_sha_unavailable"},
        }
    text = f"{oracle.issue_body_text(issue)}\n{str(evidence.get('body') or '')}"
    return {
        "outcome": "assessed",
        "assessment": oracle.assess_handoff(
            issue,
            evidence_text=text,
            current_pr_head_sha=live,
            evidence_surfaces=["issue_description", "pr_body"],
        ),
    }


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location("harvest_review_handoff", source)
    oracle = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(oracle)
    for case in sorted(Path(__file__).parent.glob("*.input.json")):
        req = json.loads(case.read_text(encoding="utf-8"))
        if req["operation"] == "handoff_cooldown_hours":
            expected = oracle.handoff_cooldown_hours(req["issue"])
        elif req["operation"] == "should_skip_handoff_check":
            expected = oracle.should_skip_handoff_check(
                req["issue"],
                now=oracle.parse_now(req["now"]),
                current_pr_head_sha=req.get("current_pr_head_sha"),
            )
        elif req["operation"] == "has_pr_binding":
            expected = oracle.has_pr_binding(req["issue"])
        elif req["operation"] == "is_pr_bound_candidate":
            expected = oracle.is_pr_bound_candidate(
                req["issue"],
                now=oracle.parse_now(req["now"]),
                completed_within_hours=req["completed_within_hours"],
            )
        elif req["operation"] == "metadata_handoff_is_current":
            expected = oracle.metadata_handoff_is_current(
                req["issue"], current_sha=req.get("current_sha")
            )
        elif req["operation"] == "repair_fingerprint":
            expected = oracle.repair_fingerprint(
                req["issue_id"], req["pr_head_sha"], req["repair_reason"]
            )
        elif req["operation"] == "compact_primary_handoff":
            expected = oracle.compact_primary_handoff(
                req.get("repair_candidates") or [], req.get("clean_handoffs") or []
            )
        elif req["operation"] == "assess_handoff":
            expected = assess(oracle, req["issue"], req["evidence"])
        else:
            raise ValueError(req["operation"])
        out = case.with_name(case.name.replace(".input.json", ".expected.json"))
        out.write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
