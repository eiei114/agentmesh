"""Generate parity outputs from the owner vault's record-direct-lane-run.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`;
it never runs a Multica command, never runs the agentmesh CLI, never touches the
vault's `mise` pin and writes only these expectation files.

Python `ValueError`/`RuntimeError` become the kit's `failed` error document with
the exact message text. `patch_source_issue` is a file function in Python; the
generator hands it an in-memory path object so the raw request text reaches the
real function unchanged (a real `Path.read_text` would translate CRLF first).
The vault wrapper reads the file that way, so the CRLF fixtures pin the crate's
behavior on raw text rather than a production input.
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
    / "record-direct-lane-run.py"
)


class MemoryIssuePath:
    """Stands in for the issue `Path`: raw text in, the written text kept."""

    def __init__(self, text):
        self.original = text
        self.written = None

    def read_text(self, encoding=None):
        return self.original

    def write_text(self, text, encoding=None, newline=None):
        self.written = text


def load_module(path):
    spec = importlib.util.spec_from_file_location("record_direct_lane_run", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def optional(request, key):
    return request.get(key)


def run_op(module, request):
    op = request["op"]
    if op == "build_direct_lane_event":
        return module.build_direct_lane_event(
            repo=request["repo"],
            source_issue=request["source_issue"],
            result=request["result"],
            scope_key=optional(request, "scope_key"),
            pr_url=optional(request, "pr_url"),
            session_file=optional(request, "session_file"),
            note=request.get("note") or "",
            ts=request["ts"],
        )
    if op == "month_key":
        return {"month_key": module.month_key(request["ts_text"])}
    if op == "build_agentmesh_record_input":
        return module.build_agentmesh_record_input(
            result=request["result"],
            scope_key=optional(request, "scope_key"),
            pr_url=optional(request, "pr_url"),
            session_file=optional(request, "session_file"),
            note=request.get("note") or "",
            ts=request["ts"],
        )
    if op == "merge_app_line_into_event":
        return module.merge_app_line_into_event(request["event"], request["payload"])
    if op == "parse_frontmatter":
        return {"metadata": module.parse_frontmatter(request["text"])}
    if op == "update_frontmatter_scalars":
        updates = {key: value for key, value in request["updates"]}
        return {"text": module.update_frontmatter_scalars(request["text"], updates)}
    if op == "append_body_note":
        return {"text": module._append_body_note(request["text"], request["note_line"])}
    if op == "patch_source_issue":
        path = MemoryIssuePath(request["text"])
        changed = module.patch_source_issue(
            path,
            result=request["result"],
            pr_url=optional(request, "pr_url"),
            session_file=optional(request, "session_file"),
            ts=request["ts"],
        )
        return {"changed": changed, "text": path.written if changed else path.original}
    raise RuntimeError(f"unknown op: {op}")


def output_for(module, request):
    try:
        return run_op(module, request)
    except (ValueError, RuntimeError) as error:
        return {"error": {"kind": "failed", "message": str(error)}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's record-direct-lane-run.py",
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
