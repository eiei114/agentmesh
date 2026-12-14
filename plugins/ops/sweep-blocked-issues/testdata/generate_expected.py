#!/usr/bin/env python3
"""Generate parity outputs with the authoritative vault Python module.

The oracle is `sweep-blocked-issues.py` itself. Its module-level imports reach
the rest of the vault controller suite (Multica clients, GitHub clients, the
state directory, lane provisioning), so this script replaces those imports with
empty stand-ins and rebuilds the two helpers the ported functions actually read
from the real source text: `lane_health.parse`/`lane_health.TERMINAL` and
`autopilot_common.metadata`/`as_list`. Nothing in the oracle touches the
network, the vault state directory or a real Multica id.
"""

from __future__ import annotations

import argparse
import ast
import importlib.util
import json
import sys
import types
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any


def helpers_from(source_path: Path, name: str, functions: set[str], constants: set[str]):
    """Load the named top-level functions and constant assignments from a file."""
    text = source_path.read_text(encoding="utf-8")
    tree = ast.parse(text)
    body = [
        node
        for node in tree.body
        if (isinstance(node, ast.FunctionDef) and node.name in functions)
        or (
            isinstance(node, ast.Assign)
            and any(isinstance(target, ast.Name) and target.id in constants for target in node.targets)
        )
    ]
    missing = functions - {node.name for node in body if isinstance(node, ast.FunctionDef)}
    if missing:
        raise RuntimeError(f"{source_path.name} is missing {sorted(missing)}")
    module = types.ModuleType(name)
    module.__dict__.update(
        json=json, Any=Any, datetime=datetime, timedelta=timedelta, timezone=timezone
    )
    exec(compile(ast.Module(body=body, type_ignores=[]), str(source_path), "exec"), module.__dict__)
    return module


def stub(name: str) -> types.ModuleType:
    module = types.ModuleType(name)
    sys.modules[name] = module
    return module


def load_authority(source_path: Path):
    scripts = source_path.parent
    for name in (
        "capability_routing_common",
        "free_implementation_lanes",
        "blocked_recovery_common",
        "free_model_slot",
        "provider_quota_common",
        "windows_subprocess",
        "work-queue-fanout",
        "native-blocked-recovery",
        "native-stall-recovery",
        "vault-worktree-maintenance",
    ):
        stub(name)
    sys.modules["work-queue-fanout"].ACTIVE = set()
    sys.modules["native-stall-recovery"].ACTIVE = set()

    daily = stub("daily_delivery_common")
    daily.STATE_DIR = Path("synthetic-state")
    daily.save_state = lambda *_args, **_kwargs: None
    daily.state_lock = lambda *_args, **_kwargs: None

    blocked_recovery = stub("blocked_recovery_common")
    blocked_recovery.assessment_context = lambda *_args, **_kwargs: {}
    blocked_recovery.sweep_policy = lambda *_args, **_kwargs: {}

    free_model_slot = stub("free_model_slot")
    free_model_slot.is_strong_profile = lambda *_args, **_kwargs: False

    quota = stub("provider_quota_common")
    quota.has_label = lambda *_args, **_kwargs: False
    quota.load_policy = lambda *_args, **_kwargs: {}
    quota.rows = lambda *_args, **_kwargs: []

    stub("windows_subprocess").run_hidden = lambda *_args, **_kwargs: None

    # The blocked sweep reads liveness and maintenance paths only through the
    # controller methods this slice does not port.
    stale = stub("stale_work_guard")
    stale.STALE_AFTER = None

    sys.modules["lane_health"] = helpers_from(
        scripts / "lane_health.py", "lane_health", {"parse"}, {"TERMINAL"}
    )
    autopilot = helpers_from(
        scripts / "autopilot_common.py",
        "autopilot_common",
        {"parse_metadata_value", "metadata", "as_list"},
        set(),
    )
    # Names the target module imports but this slice never calls.
    autopilot.MULTICA_FALLBACK = "multica"
    autopilot.native_workflow_reason = lambda *_args, **_kwargs: None
    autopilot.resolve_binary = lambda *_args, **_kwargs: "multica"
    autopilot.run_json = lambda *_args, **_kwargs: None
    sys.modules["autopilot_common"] = autopilot

    spec = importlib.util.spec_from_file_location("sweep_blocked_issues", source_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot import Python source: {source_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def oracle(authority, request):
    """Project one request the way the port answers it."""
    operation = request["op"]
    if operation == "digest":
        return authority.digest(request["value"])
    if operation == "scope":
        return authority.scope(request["issue"])
    if operation == "stamp":
        return authority.stamp(request["run"]).isoformat()
    if operation == "latest":
        return authority.latest(request["runs"])
    if operation == "urls":
        return sorted(authority.urls(request["issue"]))
    if operation == "failure_signature":
        return authority.failure_signature(request["snap"], request["kind"])
    if operation == "escalation":
        now = datetime.fromisoformat(request["now"].replace("Z", "+00:00"))
        tier, hold, failures = authority.escalation(
            request["state"],
            request["signature"],
            request["runs"],
            now,
            request.get("cooldown_hours", 6),
        )
        return {"tier": tier, "hold": hold, "failures": failures}
    if operation == "publication_work":
        return authority.publication_work(request["issue"])
    if operation == "repair_child":
        return authority.repair_child(request["issue"])
    if operation == "member_directive":
        return authority.member_directive(request["comments"])
    if operation == "human_gate":
        return authority.human_gate(request["issue"], request.get("comments", []))
    if operation == "owner_question":
        return authority.owner_question(request["issue"], request["kind"])
    raise ValueError(f"unknown fixture operation: {operation}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--python-source", required=True, type=Path)
    args = parser.parse_args()
    authority = load_authority(args.python_source.resolve())
    testdata = Path(__file__).parent
    for input_path in sorted(testdata.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        result = oracle(authority, request)
        output_path = input_path.with_name(
            input_path.name.replace(".input.json", ".expected.json")
        )
        with output_path.open("w", encoding="utf-8", newline="\n") as output_file:
            output_file.write(
                json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
            )
        print(f"wrote {output_path.name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
