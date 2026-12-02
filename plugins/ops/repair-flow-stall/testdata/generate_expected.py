#!/usr/bin/env python3
"""Generate `*.expected.json` from the vault's `repair-flow-stall.py`.

Run the vault implementation itself, never a re-implementation. Every
`<case>.input.json` carries the `op` and the fields the corresponding Python
function reads; this script rebuilds the same call and writes its result next to
the request.

Three calls take their input from the filesystem in Python, so the request is
laid back out as files in a temporary directory: `load_policy(root)` reads
`Registry/flow-stall-repair-policy.json` under `root`, and `ledger_rows(now,
directory, hours)` reads `ticks-<YYYY-MM>.jsonl` under `directory`. Those
temporary files hold only the synthetic content of the request; nothing is read
from the vault besides the module itself.

Datetimes cannot be JSON, so a result is projected the way `json.dumps` would
need it: a `datetime` becomes `isoformat()` and a tuple becomes a list. That is
the shape the Rust port returns.

A request Python rejects raises; the expected file is then the port's error
document, `{"error": {"kind": "failed", "message": <Python's message>}}`.
"""
from __future__ import annotations

import argparse
import importlib.util
import io
import json
import sys
import tempfile
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent


def load_module(path: Path):
    spec = importlib.util.spec_from_file_location("repair_flow_stall", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    # `repair-flow-stall.py` imports its siblings from the vault's Scripts
    # directory; importing it must not need a second copy of that directory.
    sys.path.insert(0, str(path.parent))
    spec.loader.exec_module(module)
    return module


def timestamp(module, text: str):
    value = module.parse_time(text)
    if value is None:
        raise SystemExit(f"a request timestamp Python cannot read: {text!r}")
    return value


def dispatch(module, request: dict, workspace: Path):
    op = request["op"]
    if op == "parse_time":
        value = module.parse_time(request["value"])
        return None if value is None else value.isoformat()
    if op == "load_policy":
        root = workspace / "policy"
        path = root / module.POLICY
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(request["policy"]), encoding="utf-8")
        return module.load_policy(root)
    if op == "ledger_rows":
        directory = workspace / "ledger"
        directory.mkdir(parents=True, exist_ok=True)
        for name, lines in request["files"].items():
            (directory / name).write_text("\n".join(lines) + "\n", encoding="utf-8")
        rows = module.ledger_rows(
            timestamp(module, request["now"]), directory, request.get("hours", 72)
        )
        return [
            {**{key: value for key, value in row.items() if key != "_at"}, "_at": row["_at"].isoformat()}
            for row in rows
        ]
    if op == "flow_status":
        rows = [{**row, "_at": timestamp(module, row["_at"])} for row in request["rows"]]
        return module.flow_status(
            timestamp(module, request["now"]), rows, request.get("stall_minutes", 60)
        )
    if op == "ai_owned":
        return module.ai_owned(request["issue"])
    if op == "eligible":
        return module.eligible(
            request["issue"],
            timestamp(module, request["now"]),
            request["stale_hours"],
            set(request.get("exclude_agents") or []),
        )
    if op == "rank":
        issues = request["issues"]
        open_ids = set(request.get("open_ids") or [])
        ranked = sorted(issues, key=lambda issue: module.rank(issue, open_ids))
        keys = []
        for issue in ranked:
            tier, touched = module.rank(issue, open_ids)
            keys.append([tier, touched.isoformat()])
        return {"keys": keys, "order": [issue.get("identifier") for issue in ranked]}
    raise SystemExit(f"unknown operation: {op}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="path to repair-flow-stall.py")
    args = parser.parse_args()

    module = load_module(args.module)
    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    with tempfile.TemporaryDirectory() as directory:
        workspace = Path(directory)
        for case in cases:
            # One directory per case: a previous case's ledger files must not be
            # visible to the next.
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
