#!/usr/bin/env python3
"""Generate `*.expected.json` from the vault's `audit-workflow-health.py`.

Run the vault implementation itself, never a re-implementation. Every
`<case>.input.json` carries the `op` and the fields the corresponding Python
function reads; this script rebuilds the same call and writes its result next to
the request.

`parse_dataview_fields` and `calendar_summary` take a `Path` in Python, and
`collect_log_smells` globs `root / PROGRESS_DIR`, so the request's documents are
laid back out as files under one temporary directory per case and the module's
directory constants are pointed at that directory. Nothing is read from the
vault besides the module and the sibling modules it imports: every note text,
log text, issue row, managed project id and CI probe result is already in the
request.

`review_scope_findings` loads the managed-project registry itself, so the
generator installs a stub module whose `load_managed_projects` returns the
request's `managed_ids`. That is the same slice the Rust port takes as an input.

Datetimes cannot be JSON, so a result is projected the way `json.dumps` needs
it: a `datetime` becomes `isoformat()`. That is the shape the Rust port returns.

`collect_log_smells` walks `glob("*.err")`, whose order the filesystem decides,
so its findings are sorted by `path` before they are written; the port reports
files in `path` order.
"""
from __future__ import annotations

import argparse
import importlib.util
import io
import json
import os
import sys
import tempfile
import types
from pathlib import Path
from types import SimpleNamespace

TESTDATA = Path(__file__).resolve().parent


def load_module(path: Path):
    spec = importlib.util.spec_from_file_location("audit_workflow_health", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    # `audit-workflow-health.py` imports its siblings from the vault's Scripts
    # directory; importing it must not need a second copy of that directory.
    sys.path.insert(0, str(path.parent))
    spec.loader.exec_module(module)
    return module


def install_registry_stub(managed_ids):
    stub = types.ModuleType("managed_projects_registry")

    def load_managed_projects(root, path):
        return {
            f"project-{index}": SimpleNamespace(multica_project_id=project_id)
            for index, project_id in enumerate(managed_ids)
        }

    stub.load_managed_projects = load_managed_projects
    sys.modules["managed_projects_registry"] = stub


def make_probe(ci):
    def probe(repo):
        value = ci.get(repo)
        # An absent or null probe stands for an inventory `gh` could not read,
        # which `github_workflow_exists()` reports as "has CI" so that it is
        # never reported as a finding.
        return True if value is None else bool(value)

    return probe


def timestamp(module, text: str):
    value = module.parse_dt(text)
    if value is None:
        raise SystemExit(f"a request timestamp Python cannot read: {text!r}")
    return value


def write_text(target: Path, text: str) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    with io.open(target, "w", encoding="utf-8", newline="") as handle:
        handle.write(text)


def dispatch(module, request: dict, workspace: Path):
    op = request["op"]
    if op == "parse_dt":
        value = module.parse_dt(request["value"])
        return None if value is None else value.isoformat()
    if op == "parse_dataview_fields":
        path = workspace / "note.md"
        write_text(path, request["text"])
        return module.parse_dataview_fields(path)
    if op == "calendar_summary":
        # The calendar directory is a vault path, so the case directory stands
        # in for it; only the note texts matter to the summary.
        module.CALENDAR_DIR = Path(".")
        for name, text in request["files"].items():
            write_text(workspace / name, text)
        return module.calendar_summary(workspace, timestamp(module, request["since"]))
    if op == "collect_log_smells":
        # The finding carries `str(path.relative_to(root))`, so the progress
        # directory is folded into the root: the request's key is that label
        # and stays free of the vault path and of the platform's separator.
        module.PROGRESS_DIR = Path(".")
        for label, entry in request["files"].items():
            target = workspace / label
            write_text(target, entry["text"])
            mtime = entry.get("mtime")
            if mtime is not None:
                seconds = timestamp(module, mtime).timestamp()
                os.utime(target, (seconds, seconds))
        return sorted(
            module.collect_log_smells(workspace, timestamp(module, request["since"])),
            key=lambda finding: finding["path"],
        )
    if op == "issue_has_project_binding":
        return module.issue_has_project_binding(request["issue"])
    if op == "projectless_review_issues":
        return module.projectless_review_issues(request["issues"])
    if op == "review_scope_findings":
        install_registry_stub(request.get("managed_ids") or [])
        return module.review_scope_findings(
            request["issues"],
            workspace,
            ci_probe=make_probe(request.get("ci") or {}),
        )
    raise SystemExit(f"unknown operation: {op}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="path to audit-workflow-health.py")
    args = parser.parse_args()

    module = load_module(args.module)
    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    with tempfile.TemporaryDirectory() as directory:
        workspace = Path(directory)
        for case in cases:
            # One directory per case: a previous case's notes and logs must not
            # be visible to the next.
            case_dir = workspace / case.name.replace(".input.json", "")
            case_dir.mkdir(parents=True, exist_ok=True)
            request = json.loads(case.read_text(encoding="utf-8"))
            try:
                expected = dispatch(module, request, case_dir)
            except Exception as exc:  # noqa: BLE001 - the port's failure shape
                expected = {"error": {"kind": "failed", "message": str(exc)}}
            target = case.with_name(case.name.replace(".input.json", ".expected.json"))
            with io.open(target, "w", encoding="utf-8", newline="\n") as handle:
                handle.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
    print(f"wrote {len(cases)} expected files from {args.module}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
