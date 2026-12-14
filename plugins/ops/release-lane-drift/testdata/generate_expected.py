#!/usr/bin/env python3
"""Generate `*.expected.json` from the vault's Python implementation.

Run `release-lane-drift.py` itself, never a re-implementation. Every
`<case>.input.json` carries the `operation` and the fields the corresponding
Python function reads; this script rebuilds the same call and writes its result
next to the request. Nothing is read from the vault besides the module: the
`## Projects` text, workflow files and collected versions are already in the
request, exactly as the Rust port receives them.
"""
from __future__ import annotations

import argparse
import dataclasses
import importlib.util
import io
import json
import sys
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent


def load_module(path: Path):
    spec = importlib.util.spec_from_file_location("release_lane_drift", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def dispatch(drift, request: dict):
    operation = request["operation"]
    if operation == "parse_semver":
        return drift.parse_semver(request.get("value"))
    if operation == "clean":
        return drift.clean(request["cell"])
    if operation == "cells":
        return drift.cells(request["line"])
    if operation == "extract_github_repo":
        return drift.extract_github_repo(request["value"])
    if operation == "parse_projects":
        return [dataclasses.asdict(project) for project in drift.parse_projects(request["text"])]
    if operation == "workflow_triggers":
        return drift.workflow_triggers(request["raw"])
    if operation == "auto_release_trigger":
        workflow = request.get("workflow")
        original = drift.read_workflow
        drift.read_workflow = lambda repo, name, token: workflow
        try:
            return drift.auto_release_trigger("owner/example", None)
        finally:
            drift.read_workflow = original
    if operation == "dispatch_entrypoint":
        workflows = request.get("workflows") or {}
        original = drift.read_workflow
        drift.read_workflow = lambda repo, name, token: workflows.get(name)
        try:
            workflow, note = drift.dispatch_entrypoint(
                "owner/example", request["triggers"], None
            )
        finally:
            drift.read_workflow = original
        return {"workflow": workflow, "note": note}
    if operation == "evaluate":
        report = drift.RepoReport(**request["report"])
        offline = request.get("offline", False)
        return drift.evaluate(report, offline=offline).to_dict()
    if operation == "build_issue_body":
        reports = [drift.RepoReport(**report) for report in request["reports"]]
        return drift.build_issue_body(reports)
    if operation == "state_sets":
        return {
            "drift_states": sorted(drift.DRIFT_STATES),
            "publishable_states": sorted(drift.PUBLISHABLE_STATES),
            "blocked_states": sorted(drift.BLOCKED_STATES),
        }
    raise SystemExit(f"unknown operation: {operation}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="path to release-lane-drift.py")
    args = parser.parse_args()

    drift = load_module(args.module)
    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    for case in cases:
        request = json.loads(case.read_text(encoding="utf-8"))
        expected = dispatch(drift, request)
        target = case.with_name(case.name.replace(".input.json", ".expected.json"))
        with io.open(target, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
    print(f"wrote {len(cases)} expected files from {args.module}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
