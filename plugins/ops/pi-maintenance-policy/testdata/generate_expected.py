"""Generate parity outputs from the owner vault's pi_maintenance.py.

Each `<name>.input.json` is a stdio request with an `op` field (`load_policy`,
`in_scope`, `new_work_allowed` or `weekly_dependabot`). This script calls the
matching Python function directly and writes `<name>.expected.json`. For
`load_policy` it writes the request's `text` to a temporary vault root at the
module's `POLICY_PATH` and calls `load(root)`, so the file read stays Python's.
It never runs a Multica command and never touches the real vault policy file.
"""

import argparse
import importlib.util
import json
import sys
import tempfile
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
    / "pi_maintenance.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("pi_maintenance", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    if op == "load_policy":
        with tempfile.TemporaryDirectory() as root:
            target = Path(root) / module.POLICY_PATH
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(request["text"], encoding="utf-8", newline="")
            return module.load(Path(root))
    if op in ("in_scope", "new_work_allowed", "weekly_dependabot"):
        return getattr(module, op)(request["key"], request["policy"])
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's pi_maintenance.py",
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
