#!/usr/bin/env python3
"""Generate parity outputs from the owner vault's high_cost_agent_gate.py.

Each `<name>.input.json` is a stdio request with an `op` field
(`validate_policy`, `evaluate_high_cost_admission` or `guard_route_hint`). This
script calls the matching Python function directly and writes
`<name>.expected.json`. It reads no policy file (`load_policy` stays in the
vault wrapper), runs no controller and calls neither Multica nor git.

- `validate_policy` -> `validate_policy(policy)`; the policy is the output.
- `evaluate_high_cost_admission` -> `evaluate_high_cost_admission(...)`.
- `guard_route_hint` -> `guard_route_hint(...)`.

`now` is parsed with the vault's own `parse_dt`, like the wrapper does. A
`HighCostPolicyError` becomes `{"error": {"kind": "failed", "message": ...}}`.
Only expected files are written; inputs are hand-authored and committed.

Usage, from the repository root:

    python plugins/ops/high-cost-agent-gate/testdata/generate_expected.py [path/to/high_cost_agent_gate.py]
"""

import importlib.util
import json
import sys
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SOURCE = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
    / "high_cost_agent_gate.py"
)


def load_module(path):
    # The module imports its sibling `autopilot_common`.
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("high_cost_agent_gate", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def run_case(module, request):
    op = request["op"]
    now = module.parse_dt(request.get("now"))
    try:
        if op == "validate_policy":
            return module.validate_policy(request["policy"])
        if op == "evaluate_high_cost_admission":
            return module.evaluate_high_cost_admission(
                request["issue"],
                request.get("suggested_agent"),
                request["runs"],
                policy=request["policy"],
                agent_name_by_id=request.get("agent_name_by_id"),
                now=now,
            )
        if op == "guard_route_hint":
            return module.guard_route_hint(
                request["issue"],
                request["runs"],
                request["route_hint"],
                policy=request["policy"],
                agent_name_by_id=request.get("agent_name_by_id"),
                now=now,
            )
    except module.HighCostPolicyError as exc:
        return {"error": {"kind": "failed", "message": str(exc)}}
    raise RuntimeError(f"unknown op: {op}")


def main():
    source = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_SOURCE
    module = load_module(source)
    inputs = sorted(TESTDATA.glob("*.input.json"))
    if not inputs:
        raise SystemExit("no *.input.json files found")
    for path in inputs:
        request = json.loads(path.read_text(encoding="utf-8"))
        expected = run_case(module, request)
        out = path.with_name(path.name.replace(".input.json", ".expected.json"))
        out.write_text(
            json.dumps(expected, indent=2, ensure_ascii=False, sort_keys=True) + "\n",
            encoding="utf-8",
        )
    print(f"wrote {len(inputs)} expected files")


if __name__ == "__main__":
    main()
