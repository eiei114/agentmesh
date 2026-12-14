"""Generate synthetic parity fixtures by executing only `agentmesh_ledger.py`.

The generator imports the ledger module by path (with `importlib`, so no
controller, selector, apply script or Multica call runs) and, for the case
reused from `test_agentmesh_precedence_ledger.py`, the sibling
`agentmesh_shadow_precedence.py` it imports nothing else from. Every expected
file is one of:

- `mod.build_agentmesh_shadow_event(...)`'s own return value, with the module's
  `now_jst()` patched to a fixed instant so no fixture invents a timestamp;
- `sorted(mod.AGENTMESH_EVENT_KINDS)`;
- `mod.append_agentmesh_shadow_event(...)`'s real decision in a temporary
  ledger directory: the single event line it wrote when the guard accepts, or
  the `ValueError` message in the shared error document when it refuses. The
  temporary directory is deleted; nothing is written to the vault.

Inputs are synthetic: `AM-nnn` candidate keys, `synthetic-hash-a`/`-b` snapshot
hashes, `synthetic-cfg-commit`, `synthetic-manifest-sha256` and a fixed
`synthetic` toolchain. No real snapshot hash, issue id, agent name or vault path
appears in a fixture.
"""

import argparse
import datetime
import importlib.util
import json
import tempfile
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

NOW = "2026-12-04T12:00:00+09:00"
SNAPSHOT_A = "synthetic-hash-a"
SNAPSHOT_B = "synthetic-hash-b"
CFG_TAG = "v0.0.0-synthetic"
CFG_COMMIT = "synthetic-cfg-commit"
CFG_TARGET = "synthetic-target"
MANIFEST = "synthetic-manifest-sha256"

# The keyword arguments `build_agentmesh_shadow_event` accepts. `op` and
# `now_jst` are this crate's request envelope, not Python arguments.
BUILD_KWARGS = (
    "precedence",
    "cfg_tag",
    "cfg_commit",
    "cfg_target",
    "release_manifest_sha256",
    "shadow",
    "controller",
    "run_source",
    "project_key",
)


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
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


def precedence(**overrides):
    """A synthetic `classify_shadow_outcome` document."""
    document = {
        "authority_mode": "python",
        "failure_code": None,
        "event_kind": "agentmesh_shadow_match",
        "detail_code": None,
        "compare_skipped": False,
        "fallback_taken": False,
        "apply_authority": "python",
        "selection_source": "python",
        "allow_apply": True,
        "forbid_apply": False,
        "python_snapshot_hash": SNAPSHOT_A,
        "agentmesh_snapshot_hash": SNAPSHOT_A,
        "python_candidate_keys": ["AM-201"],
        "agentmesh_candidate_keys": ["AM-201"],
        "apply_both_forbidden": True,
    }
    document.update(overrides)
    return document


def build_request(ledger, shadow, **overrides):
    request = {
        "op": "build_agentmesh_shadow_event",
        "now_jst": NOW,
        "cfg_tag": CFG_TAG,
        "cfg_commit": CFG_COMMIT,
        "cfg_target": CFG_TARGET,
        "release_manifest_sha256": MANIFEST,
        "shadow": shadow,
    }
    request.update(overrides)
    return request


def build_event(mod, request):
    """The module's own `build_agentmesh_shadow_event(**request)` value."""
    kwargs = {key: request[key] for key in BUILD_KWARGS if key in request}
    return mod.build_agentmesh_shadow_event(**kwargs)


def guard(mod, event):
    """Python's guard decision for an event dict, in the crate's wire shape."""
    try:
        with tempfile.TemporaryDirectory() as tmp:
            path = mod.append_agentmesh_shadow_event(Path(tmp), event)
            lines = [
                json.loads(line)
                for line in path.read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            assert len(lines) == 1, lines
            return lines[0]
    except ValueError as exc:
        return {"error": {"kind": "invalid_request", "message": str(exc)}}


def cases(ledger, precedence_mod):
    """Yield `(name, request, expected)` triples."""

    # --- reused from test_agentmesh_precedence_ledger.py --------------------
    yield (
        "event-kinds-cover-plan-codes",
        # test_event_kinds_cover_plan_codes
        {"op": "event_kinds"},
        {"event_kinds": sorted(ledger.AGENTMESH_EVENT_KINDS)},
    )

    shadow_failed = {
        "ok": False,
        "error": "boom",
        "backend": "app_run",
        "latency_ms": 2,
    }
    classified = precedence_mod.classify_shadow_outcome(
        authority_mode="python",
        python_compact=compact(["AM-201"]),
        python_ok=True,
        shadow=shadow_failed,
        compare=None,
    )
    reused = build_request(ledger, shadow_failed, precedence=classified)
    reused_event = build_event(ledger, reused)
    yield (
        "append-secret-free-event-builder-only",
        # test_append_secret_free_event_to_tmp_ledger, builder part
        reused,
        reused_event,
    )

    # --- branches the Python tests do not cover ----------------------------
    unknown_kind = build_request(
        ledger,
        shadow_failed,
        precedence=precedence(event_kind="agentmesh_not_a_plan_code"),
    )
    yield (
        "unknown-event-kind-falls-back",
        unknown_kind,
        build_event(ledger, unknown_kind),
    )

    bare_string_keys = build_request(
        ledger,
        None,
        precedence=precedence(
            python_candidate_keys="AM-201",
            agentmesh_candidate_keys="AM-202",
        ),
    )
    yield (
        "python-candidate-keys-bare-string",
        bare_string_keys,
        build_event(ledger, bare_string_keys),
    )

    error_without_code = build_request(
        ledger,
        {"ok": False, "error": "boom", "backend": "app_run", "latency_ms": 7},
        precedence=precedence(failure_code=None, event_kind="agentmesh_shadow_match"),
    )
    yield (
        "shadow-error-without-failure-code",
        error_without_code,
        build_event(ledger, error_without_code),
    )

    defaults = build_request(ledger, None, precedence=precedence())
    yield ("defaults-applied", defaults, build_event(ledger, defaults))

    empty_shadow = build_request(
        ledger, {}, precedence=precedence(agentmesh_snapshot_hash=SNAPSHOT_B)
    )
    yield (
        "shadow-empty-object-emits-block",
        empty_shadow,
        build_event(ledger, empty_shadow),
    )

    coercions = build_request(
        ledger,
        {"ok": 1, "backend": "app_run", "latency_ms": 0},
        precedence=precedence(
            event_kind="agentmesh_shadow_skipped",
            failure_code="",
            fallback_taken=1,
            compare_skipped="no",
            allow_apply=0,
        ),
    )
    yield ("bool-coercions", coercions, build_event(ledger, coercions))

    forwarded = precedence(
        previous_tag="v0.0.0-previous-synthetic",
        toolchain={"archive": "synthetic-archive", "target": CFG_TARGET},
        python_candidate_keys=["AM-201", "AM-202"],
        agentmesh_candidate_keys=["AM-201", "AM-202"],
    )
    shuffled = dict(reversed(list(forwarded.items())))
    toolchain = build_request(
        ledger,
        {"ok": True, "backend": "select_snapshot", "latency_ms": 3},
        precedence=shuffled,
        controller="backlog-promoter",
        run_source="autopilot",
        project_key="vault",
    )
    yield (
        "nonempty-toolchain-and-previous-tag",
        toolchain,
        build_event(ledger, toolchain),
    )

    absent_authority = build_request(
        ledger,
        None,
        precedence=precedence(
            event_kind="agentmesh_shadow_skipped",
            authority_mode=None,
            apply_authority=None,
            selection_source=None,
            allow_apply=False,
        ),
    )
    yield (
        "feedback-note-none-authority",
        absent_authority,
        build_event(ledger, absent_authority),
    )

    # --- the ledger guard --------------------------------------------------
    yield (
        "validate-accepts-built-event",
        {"op": "validate_ledger_event", "event": reused_event},
        guard(ledger, reused_event),
    )

    token_event = dict(reused_event, api_token="synthetic-redacted-value")
    yield (
        "validate-refuses-token-key",
        {"op": "validate_ledger_event", "event": token_event},
        guard(ledger, token_event),
    )

    sidecar_event = dict(reused_event, sidecar_body="synthetic-sidecar-body")
    yield (
        "validate-refuses-sidecar-body-key",
        {"op": "validate_ledger_event", "event": sidecar_event},
        guard(ledger, sidecar_event),
    )

    upper_event = dict(reused_event, Auth_Token="synthetic-redacted-value")
    yield (
        "validate-refuses-uppercase-token-key",
        {"op": "validate_ledger_event", "event": upper_event},
        guard(ledger, upper_event),
    )

    kind_event = dict(reused_event, event_kind="agentmesh_not_a_plan_code")
    yield (
        "validate-refuses-unknown-event-kind",
        {"op": "validate_ledger_event", "event": kind_event},
        guard(ledger, kind_event),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to agentmesh_ledger.py")
    args = parser.parse_args()
    path = Path(args.module).resolve()
    ledger = load_module("agentmesh_ledger", path)
    precedence_mod = load_module(
        "agentmesh_shadow_precedence", path.parent / "agentmesh_shadow_precedence.py"
    )
    # Pin the clock: the crate takes `now_jst` from the request instead.
    fixed = datetime.datetime.fromisoformat(NOW)
    ledger.now_jst = lambda: fixed
    assert ledger.now_jst().isoformat() == NOW

    names = []
    for name, request, expected in cases(ledger, precedence_mod):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        for suffix, document in (("input", request), ("expected", expected)):
            target = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            target.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
