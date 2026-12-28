#!/usr/bin/env python3
"""Generate `*.expected.json` from the vault's `repair-stuck-autopilots.py`.

Run the vault implementation itself, never a re-implementation. Every
`<case>.input.json` carries the `op` and the fields the corresponding Python
function reads; this script rebuilds the same call and writes its result next to
the request.

* `run_outcome`, `external_failure_class` and `stuck_evidence` call the module
  functions directly.
* `open_jobs` calls `AutopilotRepair.open_jobs` on an instance built over a fake
  flow.
* `native_todo_handler` calls `native_todo_handler(api, project_id)` with a fake
  `api` that returns the request's `project_response` / `workflow_response`.
* `job_body` rebuilds each run's `result` with `json.loads(result_text)` and
  calls `job_body`.
* `plan_repair` calls `AutopilotRepair.repair(now, attempts, result,
  apply=False)` on a fake flow. The flow's `inventory()` returns the request's
  `issues`, its `lane_slots()` returns the ordered `lane_slots` list as an
  insertion-ordered dict, and its `api` answers `autopilot list`,
  `autopilot runs <id>`, `project get` and `workflow get` from the request.
  Nothing is read from the vault besides the module itself, and no state file
  or Multica call is made.

A request that makes Python raise (`ValueError("native_todo_lead_not_agent")`
and friends) becomes the port's error document,
`{"error": {"kind": "failed", "message": <Python's message>}}`.

`BRIEF` is a `pathlib.Path` in the module, so `job_body()` renders it with the
platform separator. The vault runs on Windows; generate on Windows (the script
refuses elsewhere) so the fixtures hold the separator the owner's runtime emits.
"""
from __future__ import annotations

import argparse
import importlib.util
import io
import json
import os
import sys
import tempfile
from datetime import datetime
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent


def load_module(path: Path):
    spec = importlib.util.spec_from_file_location("repair_stuck_autopilots", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    # The module imports its siblings (`autopilot_common`, `daily_delivery_common`)
    # from the vault's Scripts directory.
    sys.path.insert(0, str(path.parent))
    spec.loader.exec_module(module)
    return module


def aware(text: str) -> datetime:
    value = datetime.fromisoformat(text.replace("Z", "+00:00"))
    if value.tzinfo is None:
        raise SystemExit(f"a request timestamp must be aware: {text!r}")
    return value


class FakeFlow:
    """The slice of `FlowRepair` that `repair()` touches, fed from a request."""

    def __init__(self, request: dict):
        self.request = request

        def api(args, stdin=None):
            if args[:2] == ["project", "get"]:
                return request.get("project_response")
            if args[:2] == ["workflow", "get"]:
                return request.get("workflow_response")
            if args[:2] == ["autopilot", "list"]:
                return request.get("autopilots_response")
            if args[:2] == ["autopilot", "runs"]:
                return request.get("runs_by_autopilot", {}).get(args[2], [])
            raise SystemExit(f"unexpected call: {args}")

        self.api = api

    def inventory(self):
        return self.request.get("issues", [])

    def lane_slots(self, issues, jobs):
        slots = {}
        for entry in self.request.get("lane_slots", []):
            if entry["lane"] in slots:
                raise SystemExit(f"duplicate lane: {entry['lane']}")
            slots[entry["lane"]] = entry["slots"]
        return slots


def repairer(module, request: dict, now: datetime, root: Path):
    return module.AutopilotRepair(
        root, flow=FakeFlow(request), now=lambda: now, state_path=root / "state.json"
    )


def dispatch(module, request: dict, workspace: Path):
    op = request["op"]
    if op == "run_outcome":
        return module.run_outcome(request["run"])
    if op == "external_failure_class":
        return module.external_failure_class(request["failure_reason"])
    if op == "stuck_evidence":
        if "needed" in request:
            return module.stuck_evidence(request["runs"], request["needed"])
        return module.stuck_evidence(request["runs"])
    if op == "open_jobs":
        flow_request = {"issues": request["issues"]}
        now = aware("2026-11-15T12:00:00Z")
        return repairer(module, flow_request, now, workspace).open_jobs(request["issues"])
    if op == "native_todo_handler":
        flow = FakeFlow(request)
        return module.native_todo_handler(flow.api, module.VAULT_PROJECT_ID)
    if op == "job_body":
        evidence = []
        for run in request["evidence"]:
            run = dict(run)
            run["result"] = json.loads(run.pop("result_text"))
            evidence.append(run)
        return module.job_body(request["autopilot"], evidence)
    if op == "plan_repair":
        now = aware(request["now"])
        result = {"ok": True, "apply": False, "stuck": [], "dispatched": [], "skipped": {}, "errors": []}
        attempts = json.loads(json.dumps(request["attempts"]))
        repairer(module, request, now, workspace).repair(now, attempts, result, apply=False)
        if attempts != request["attempts"]:
            raise SystemExit("a dry-run plan must not change attempts")
        return result
    raise SystemExit(f"unknown operation: {op}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="path to repair-stuck-autopilots.py")
    args = parser.parse_args()
    if os.name != "nt":
        raise SystemExit("generate on Windows: job_body() renders BRIEF with the platform separator")

    module = load_module(args.module)
    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    with tempfile.TemporaryDirectory() as directory:
        for case in cases:
            workspace = Path(directory) / case.name.replace(".input.json", "")
            workspace.mkdir(parents=True, exist_ok=True)
            request = json.loads(case.read_text(encoding="utf-8"))
            try:
                expected = dispatch(module, request, workspace)
            except (ValueError, RuntimeError, OSError, KeyError, TypeError, AttributeError) as exc:
                expected = {"error": {"kind": "failed", "message": str(exc)}}
            target = case.with_name(case.name.replace(".input.json", ".expected.json"))
            with io.open(target, "w", encoding="utf-8", newline="\n") as handle:
                handle.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
    print(f"wrote {len(cases)} expected files from {args.module}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
