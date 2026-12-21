"""Generate parity outputs from the owner vault's compact-multica-agent-instructions.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`.
A `CompactionError` becomes the `compaction` payload the crate returns:
`{"ok": false, "error_code": "compaction", "error": "<message>"}`. It never
runs a Multica command, never reads the instruction policy and never touches the
vault's `mise` pin. It writes only these expectation files.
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
    / "compact-multica-agent-instructions.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("compact_multica_agent_instructions", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def run(module, request):
    op = request["op"]
    if op == "sha256_text":
        return module.sha256_text(request["text"])
    if op == "normalize":
        return module.normalize(request["text"])
    if op == "replace_between":
        return module.replace_between(
            request["text"],
            request["start_marker"],
            request["end_marker"],
            request["replacement"],
        )
    if op == "replace_productive_block":
        return module.replace_productive_block(request["text"], request["productive_brief"])
    if op == "compact_instructions":
        return module.compact_instructions(
            request["source"], request["productive_brief"], request["pr_brief"]
        )
    if op == "validate_compacted_output":
        return module.validate_compacted_output(
            request["target"], request["compacted"], request["agent_id"]
        )
    if op == "select_targets":
        return module.select_targets(
            request["targets"],
            request.get("include_ids") or [],
            request.get("exclude_ids") or [],
        )
    raise RuntimeError(f"unknown op: {op}")


def output_for(module, request):
    try:
        return run(module, request)
    except module.CompactionError as error:
        return {"ok": False, "error_code": "compaction", "error": str(error)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's compact-multica-agent-instructions.py",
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
