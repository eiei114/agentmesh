"""Generate parity outputs from the owner vault's work_unit_policy.py.

Each `<name>.input.json` is a stdio request with an `op` field
(`evaluate_work_unit_admission` or `normalize_work_unit_terminal`). This script
calls the matching Python function directly and writes `<name>.expected.json`;
it never runs a Multica command and never touches the vault's `mise` pin.

The vault tests that shell out to `record-autopilot-metrics.py` are not ported
and have no fixture here; see `testdata/README.md`.
"""

import argparse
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
    / "work_unit_policy.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("work_unit_policy", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    if op == "evaluate_work_unit_admission":
        return module.evaluate_work_unit_admission(request["issue"])
    if op == "normalize_work_unit_terminal":
        return module.normalize_work_unit_terminal(request["payload"])
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's work_unit_policy.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = output_for(module, request)
        expected_path = input_path.with_name(
            input_path.name.removesuffix(".input.json") + ".expected.json"
        )
        expected_path.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected_path.name}")


if __name__ == "__main__":
    main()
