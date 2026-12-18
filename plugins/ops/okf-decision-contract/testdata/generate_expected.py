"""Generate parity outputs from the owner vault's okf_decision_contract.py.

Each `<name>.input.json` is a stdio request with an `op` field
(`normalize_decision_metadata`, `serves_default`, `_decision_status` or
`_string_tuple`). This script calls the matching Python function directly and
writes `<name>.expected.json`; a `DecisionContractError` becomes the kit's
`{"error": {"kind": "failed", "message": ...}}` document. It never runs a
Multica command and never touches the vault's `mise` pin.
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
    / "okf_decision_contract.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("okf_decision_contract", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    try:
        if op == "normalize_decision_metadata":
            return module.normalize_decision_metadata(request["frontmatter"])
        if op == "serves_default":
            return module.serves_default(request["metadata"])
        if op == "_decision_status":
            return {"decision_status": module._decision_status(request["frontmatter"])}
        if op == "_string_tuple":
            return {"values": module._string_tuple(request["value"])}
    except module.DecisionContractError as exc:
        return {"error": {"kind": "failed", "message": str(exc)}}
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's okf_decision_contract.py",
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
