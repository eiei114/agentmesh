#!/usr/bin/env python3
"""Generate parity outputs with the authoritative vault Python module.

The module under test is the vault's `Scripts/resume-review-repairs.py`. Its
imports need the vault script directories on `sys.path`; the plugin's functions
read no Multica, Git or journal data, and the journal cases are written to a
temporary directory only by this oracle.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import sys
import tempfile
from pathlib import Path


def load_authority(source_path: Path, script_paths: list[Path]):
    for path in reversed(script_paths):
        sys.path.insert(0, str(path))
    spec = importlib.util.spec_from_file_location("resume_review_repairs", source_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot import Python source: {source_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def expected_for(authority, request: dict):
    operation = request["op"]
    if operation == "canonical_body":
        return authority.canonical_body(request["body"])
    if operation == "latest_completed":
        try:
            return authority.latest_completed(request.get("rows"))
        except ValueError as exc:
            return {"error": {"kind": "failed", "message": str(exc)}}
    if operation == "continuation_plan":
        now = authority.parse_dt(request["now"])
        if now is None:
            raise ValueError("fixture now must be a valid timestamp")
        return authority.continuation_plan(request["snapshot"], request["state"], now=now)
    if operation == "recovery_health":
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for entry in request.get("journal", {}).get("entries", []):
                (root / (entry["stem"] + ".json")).write_text(entry["text"], encoding="utf-8")
            return authority.recovery_health(request["issues"], directory=root)
    raise ValueError(f"unknown fixture operation: {operation}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--python-source", required=True, type=Path)
    parser.add_argument(
        "--vault-scripts",
        required=True,
        type=Path,
        action="append",
        help="vault script directory the module imports from; repeatable",
    )
    args = parser.parse_args()
    module_path = args.python_source.resolve()
    script_paths = [module_path.parent, *(path.resolve() for path in args.vault_scripts)]
    authority = load_authority(module_path, script_paths)
    testdata = Path(__file__).parent
    for input_path in sorted(testdata.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        result = expected_for(authority, request)
        output_path = input_path.with_name(input_path.name.replace(".input.json", ".expected.json"))
        with output_path.open("w", encoding="utf-8", newline="\n") as output_file:
            output_file.write(
                json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
            )
        print(f"wrote {output_path.name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
