"""Generate parity outputs from the owner vault's qoder-patch.py.

Each `<name>.input.json` is a stdio request with an `op` field (`parse`,
`latest`, `usable_reasons` or `evaluate_latest`). This script calls the
matching Python function directly and writes `<name>.expected.json`. It never
runs `multica`, `git` or the module's `main`, and it never touches the vault's
`mise` pin. `evaluate_latest` composes `latest` and `usable_reasons` the way
the module's `main` builds its report (`usable` is `not reasons`).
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
    / "qoder-patch.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("qoder_patch", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    if op == "parse":
        return module.parse(request["text"])
    if op == "latest":
        return module.latest(request["comments"])
    if op == "usable_reasons":
        return module.usable_reasons(request["parsed"])
    if op == "evaluate_latest":
        parsed = module.latest(request["comments"])
        reasons = module.usable_reasons(parsed)
        return {"parsed": parsed, "reasons": reasons, "usable": not reasons}
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's qoder-patch.py",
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
