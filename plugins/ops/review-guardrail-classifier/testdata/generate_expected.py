"""Generate parity outputs from the owner vault's review_guardrails.py.

Each `<name>.input.json` is a stdio request with an `op` field
(`normalize_finding_text`, `classify_guardrail`, `evidence_id` or
`build_evidence_record`). This script imports the Python module and calls the
matching function directly, then writes `<name>.expected.json`. It never runs a
Multica command, never touches the vault's `mise` pin and reads no vault data:
every input here is synthetic.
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
    / "review_guardrails.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("review_guardrails", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    if op == "normalize_finding_text":
        return module.normalize_finding_text(*request["values"])
    if op == "classify_guardrail":
        return module.classify_guardrail(*request["values"])
    if op == "evidence_id":
        return module.evidence_id(request["record"])
    if op == "build_evidence_record":
        return module.build_evidence_record(
            request["finding"],
            observed_at=request["observed_at"],
            repo=request["repo"],
            pr_url=request["pr_url"],
            pr_number=request["pr_number"],
            source_issue_key=request["source_issue_key"],
        )
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's review_guardrails.py",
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
