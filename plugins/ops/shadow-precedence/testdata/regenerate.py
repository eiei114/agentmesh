"""Generate synthetic parity fixtures by executing only the precedence helpers.

The generator imports nothing but `agentmesh_shadow_precedence.py`; no
controller, selector, ledger writer or Multica call runs. Every expected file is
the module's own return value for the matching input, so a Rust decision that
differs from Python fails the suite.

Each request is one call: `classify_shadow_outcome` reads `authority_mode`,
`python_compact`, `python_ok`, `shadow` and `compare`, and
`resolve_apply_candidate_set` reads `payload`. A JSON `null` is Python's `None`.

Inputs are synthetic: `AM-nnn` identifier keys, `iss-nnn` ids and
`synthetic-hash-a`/`-b` snapshot hashes. No real snapshot hash, issue id or
agent name appears in a fixture.
"""

import argparse
import importlib.util
import json
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

SNAPSHOT_A = "synthetic-hash-a"
SNAPSHOT_B = "synthetic-hash-b"


def load_module(path):
    spec = importlib.util.spec_from_file_location("agentmesh_shadow_precedence", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def compact(keys, snap_hash=SNAPSHOT_A):
    return {
        "promotion_candidates": [{"issue_key": key} for key in keys],
        "run_context": {"consumed_snapshot_hash": snap_hash},
        "warnings": [],
    }


def shadow(keys, snap_hash=SNAPSHOT_A, ok=True, error=None):
    document = {
        "ok": ok,
        "compact": compact(keys, snap_hash),
        "backend": "select_snapshot",
        "latency_ms": 3,
    }
    if error is not None:
        document = {key: value for key, value in document.items() if key != "compact"}
        document["error"] = error
    return document


def candidates(*keys):
    return [
        {
            "issue_key": key,
            "issue_id": "iss-" + key.lower().replace("-", ""),
            "promotion_metadata_complete": False,
            "apply_metadata": {"set_keys": {}, "remove_keys": []},
        }
        for key in keys
    ]


def classify(**fields):
    request = {"op": "classify_shadow_outcome"}
    request.update(fields)
    return request


def resolve(run_context, promotion_candidates=None, agentmesh=None, age_boost=None):
    payload = {}
    if run_context is not None:
        payload["run_context"] = run_context
    payload["promotion_candidates"] = promotion_candidates or []
    payload["agentmesh_promotion_candidates"] = agentmesh or []
    payload["age_boost_actions"] = age_boost or []
    return {"op": "resolve_apply_candidate_set", "payload": payload}


def cases(mod):
    """Yield (name, request, expected) triples, expected produced by the module."""
    # --- cases reused from test_agentmesh_precedence_ledger.py ---------------
    yield (
        "match-keeps-python-apply",
        # test_match_keeps_python_apply_under_python_authority
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-201"]),
            compare={"ok": True, "mismatch_count": 0},
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-201"]),
            compare={"ok": True, "mismatch_count": 0},
        ),
    )
    yield (
        "mismatch-falls-back-to-python",
        # test_mismatch_falls_back_to_python_never_agentmesh
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-999"]),
            compare={"ok": False, "mismatch_count": 2},
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-999"]),
            compare={"ok": False, "mismatch_count": 2},
        ),
    )
    yield (
        "snapshot-identity-skips-compare",
        # test_snapshot_identity_skips_compare
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"], SNAPSHOT_A),
            python_ok=True,
            shadow=shadow(["AM-201"], SNAPSHOT_B),
            compare={"ok": True, "mismatch_count": 0},
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"], SNAPSHOT_A),
            python_ok=True,
            shadow=shadow(["AM-201"], SNAPSHOT_B),
            compare={"ok": True, "mismatch_count": 0},
        ),
    )
    crashed = shadow([], ok=False, error="plugin crashed")
    yield (
        "selector-failure-nonblocking-for-python",
        # test_agentmesh_selector_failure_nonblocking_for_python
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=crashed,
            compare=None,
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=crashed,
            compare=None,
        ),
    )
    yield (
        "canary-mismatch-python-fallback",
        # test_canary_mismatch_uses_python_fallback_event
        classify(
            authority_mode="canary",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-999"]),
            compare={"ok": False, "mismatch_count": 1},
        ),
        mod.classify_shadow_outcome(
            authority_mode="canary",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-999"]),
            compare={"ok": False, "mismatch_count": 1},
        ),
    )
    yield (
        "canary-exact-match-agentmesh-authority",
        # test_canary_exact_match_allows_agentmesh_authority
        classify(
            authority_mode="canary",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-201"]),
            compare={"ok": True, "mismatch_count": 0},
        ),
        mod.classify_shadow_outcome(
            authority_mode="canary",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=shadow(["AM-201"]),
            compare={"ok": True, "mismatch_count": 0},
        ),
    )
    python_only = {
        "run_context": {
            "authority_mode": "python",
            "apply_authority": "python",
            "apply_both_forbidden": True,
        },
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "python-authority-ignores-agentmesh-set",
        # test_python_authority_ignores_agentmesh_sibling_set
        {"op": "resolve_apply_candidate_set", "payload": python_only},
        mod.resolve_apply_candidate_set(python_only),
    )
    dual = {
        "run_context": {"apply_authority": "dual", "apply_both": True},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
    }
    yield (
        "dual-apply-marker-blocks-all",
        # test_dual_apply_marker_blocks_all
        {"op": "resolve_apply_candidate_set", "payload": dual},
        mod.resolve_apply_candidate_set(dual),
    )

    # --- synthetic cases the Python tests imply but do not cover ------------
    unknown_mode = {
        "authority_mode": "partial-rollout",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": shadow(["AM-201"]),
        "compare": {"ok": True, "mismatch_count": 0},
    }
    yield (
        "unknown-authority-mode-coerced-to-python",
        classify(**unknown_mode),
        mod.classify_shadow_outcome(**unknown_mode),
    )
    artifact_error = shadow(
        [], ok=False, error="release-manifest sha256 mismatch for toolchain pin"
    )
    yield (
        "shadow-error-artifact-needle",
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=artifact_error,
            compare=None,
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=artifact_error,
            compare=None,
        ),
    )
    plain_error = shadow([], ok=False, error="selector raised KeyError('status')")
    yield (
        "shadow-error-not-artifact-needle",
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=plain_error,
            compare=None,
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=plain_error,
            compare=None,
        ),
    )
    empty_compare = {
        "authority_mode": "python",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": shadow(["AM-201"]),
        "compare": {},
    }
    yield (
        "compare-empty-object",
        classify(**empty_compare),
        mod.classify_shadow_outcome(**empty_compare),
    )
    absent_compare = {
        "authority_mode": "python",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": shadow(["AM-201"]),
        "compare": None,
    }
    yield (
        "compare-absent",
        classify(**absent_compare),
        mod.classify_shadow_outcome(**absent_compare),
    )
    python_failed = {
        "authority_mode": "python",
        "python_compact": compact(["AM-201"]),
        "python_ok": False,
        "shadow": shadow(["AM-201"]),
        "compare": {"ok": True, "mismatch_count": 0},
    }
    yield (
        "python-selector-failure-forbids-apply",
        classify(**python_failed),
        mod.classify_shadow_outcome(**python_failed),
    )
    python_absent = {
        "authority_mode": "canary",
        "python_compact": None,
        "python_ok": True,
        "shadow": shadow(["AM-201"]),
        "compare": {"ok": True, "mismatch_count": 0},
    }
    yield (
        "python-compact-absent-forbids-apply",
        classify(**python_absent),
        mod.classify_shadow_outcome(**python_absent),
    )
    shadow_absent = {
        "authority_mode": "python",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": None,
        "compare": None,
    }
    yield (
        "shadow-skipped-when-absent",
        classify(**shadow_absent),
        mod.classify_shadow_outcome(**shadow_absent),
    )
    long_error = shadow([], ok=False, error="abcde\n" + "f" * 84 + "\ntail")
    yield (
        "detail-code-truncated-at-80",
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=long_error,
            compare=None,
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=long_error,
            compare=None,
        ),
    )
    no_error_text = shadow([], ok=False, error="")
    yield (
        "shadow-error-empty-detail",
        classify(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=no_error_text,
            compare=None,
        ),
        mod.classify_shadow_outcome(
            authority_mode="python",
            python_compact=compact(["AM-201"]),
            python_ok=True,
            shadow=no_error_text,
            compare=None,
        ),
    )
    canary_artifact = {
        "authority_mode": "canary",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": artifact_error,
        "compare": None,
    }
    yield (
        "canary-artifact-invalid-fallback",
        classify(**canary_artifact),
        mod.classify_shadow_outcome(**canary_artifact),
    )
    agentmesh_match = {
        "authority_mode": "agentmesh",
        "python_compact": compact(["AM-201", "AM-202"]),
        "python_ok": True,
        "shadow": shadow(["AM-201", "AM-202"]),
        "compare": {"ok": True, "mismatch_count": 0},
    }
    yield (
        "agentmesh-mode-exact-match",
        classify(**agentmesh_match),
        mod.classify_shadow_outcome(**agentmesh_match),
    )
    agentmesh_no_shadow = {
        "authority_mode": "agentmesh",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": None,
        "compare": None,
    }
    yield (
        "agentmesh-mode-shadow-skipped",
        classify(**agentmesh_no_shadow),
        mod.classify_shadow_outcome(**agentmesh_no_shadow),
    )
    invariant = {
        "authority_mode": "canary",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": shadow(["AM-201"]),
        "compare": {"ok": True, "mismatch_count": 0},
    }
    yield (
        "apply-both-forbidden-always-true",
        classify(**invariant),
        mod.classify_shadow_outcome(**invariant),
    )
    identity_with_keys = {
        "authority_mode": "canary",
        "python_compact": compact(["AM-201"]),
        "python_ok": True,
        "shadow": shadow(["AM-999"], SNAPSHOT_B),
        "compare": None,
    }
    yield (
        "identity-mismatch-before-missing-compare",
        classify(**identity_with_keys),
        mod.classify_shadow_outcome(**identity_with_keys),
    )

    # resolve_apply_candidate_set branches
    forbid = {
        "run_context": {"apply_authority": "python", "forbid_apply": True},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-forbid-apply",
        {"op": "resolve_apply_candidate_set", "payload": forbid},
        mod.resolve_apply_candidate_set(forbid),
    )
    apply_both_only = {
        "run_context": {"apply_authority": "python", "apply_both": True},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-apply-both-flag-without-dual",
        {"op": "resolve_apply_candidate_set", "payload": apply_both_only},
        mod.resolve_apply_candidate_set(apply_both_only),
    )
    agentmesh_blocked = {
        "run_context": {
            "authority_mode": "canary",
            "apply_authority": "agentmesh",
            "failure_code": "shadow_mismatch",
        },
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-agentmesh-authority-blocked",
        {"op": "resolve_apply_candidate_set", "payload": agentmesh_blocked},
        mod.resolve_apply_candidate_set(agentmesh_blocked),
    )
    agentmesh_under_python = {
        "run_context": {
            "authority_mode": "python",
            "apply_authority": "agentmesh",
            "failure_code": None,
        },
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "agentmesh-apply-authority-under-python-mode",
        {"op": "resolve_apply_candidate_set", "payload": agentmesh_under_python},
        mod.resolve_apply_candidate_set(agentmesh_under_python),
    )
    agentmesh_no_candidates = {
        "run_context": {"authority_mode": "agentmesh", "apply_authority": "agentmesh"},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": [],
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-agentmesh-authority-without-agentmesh-candidates",
        {"op": "resolve_apply_candidate_set", "payload": agentmesh_no_candidates},
        mod.resolve_apply_candidate_set(agentmesh_no_candidates),
    )
    agentmesh_selected = {
        "run_context": {"authority_mode": "agentmesh", "apply_authority": "agentmesh"},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-777", "AM-778"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-agentmesh-authority-selected",
        {"op": "resolve_apply_candidate_set", "payload": agentmesh_selected},
        mod.resolve_apply_candidate_set(agentmesh_selected),
    )
    python_without_sibling = {
        "run_context": {"authority_mode": "python", "apply_authority": "python"},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": [],
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-python-authority-without-agentmesh-set",
        {"op": "resolve_apply_candidate_set", "payload": python_without_sibling},
        mod.resolve_apply_candidate_set(python_without_sibling),
    )
    no_run_context = {
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-missing-run-context",
        {"op": "resolve_apply_candidate_set", "payload": no_run_context},
        mod.resolve_apply_candidate_set(no_run_context),
    )
    shadow_mode = {
        "run_context": {"authority_mode": "shadow", "apply_authority": "python"},
        "promotion_candidates": candidates("AM-201"),
        "agentmesh_promotion_candidates": candidates("AM-999"),
        "age_boost_actions": candidates("AM-050"),
    }
    yield (
        "resolve-shadow-mode-ignores-agentmesh-set",
        {"op": "resolve_apply_candidate_set", "payload": shadow_mode},
        mod.resolve_apply_candidate_set(shadow_mode),
    )
    mixed_rows = {
        "run_context": {"authority_mode": "python", "apply_authority": "python"},
        "promotion_candidates": [*candidates("AM-201"), "not-a-candidate", None, 7],
        "agentmesh_promotion_candidates": [None, *candidates("AM-999"), "not-a-candidate"],
        "age_boost_actions": ["not-an-action", *candidates("AM-050"), None],
    }
    yield (
        "resolve-filters-non-object-rows",
        {"op": "resolve_apply_candidate_set", "payload": mixed_rows},
        mod.resolve_apply_candidate_set(mixed_rows),
    )
    empty_lists = {
        "run_context": {"authority_mode": "python", "apply_authority": "python"},
        "promotion_candidates": [],
        "agentmesh_promotion_candidates": [],
        "age_boost_actions": [],
    }
    yield (
        "resolve-empty-candidate-lists",
        {"op": "resolve_apply_candidate_set", "payload": empty_lists},
        mod.resolve_apply_candidate_set(empty_lists),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to agentmesh_shadow_precedence.py")
    args = parser.parse_args()
    mod = load_module(Path(args.module).resolve())

    names = []
    for name, request, expected in cases(mod):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        for suffix, document in (("input", request), ("expected", expected)):
            path = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            path.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
