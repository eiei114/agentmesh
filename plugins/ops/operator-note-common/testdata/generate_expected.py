"""Generate parity outputs from the owner vault's operator_note_common.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`.
Side effects are replaced by recorders, so it never runs a Multica command,
creates a temp file or reads the clock:

- `datetime` in the module is replaced by a stub whose `now()` returns the
  request's `generated_at`;
- `run_checked`, `set_issue_metadata` and `add_issue_comment` record their call
  as a plan step instead of running it;
- the `run_json` callable returns the request's `runs`.

Python exceptions become `{"error": {"kind": "failed", "message": str(exc)}}`.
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
    / "operator_note_common.py"
)


def load_module(path):
    # The module imports `windows_subprocess` from its own directory.
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("operator_note_common", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class Recorder:
    def __init__(self, module, generated_at):
        self.steps = []
        recorder = self

        class FakeNow:
            def isoformat(self):
                return generated_at

        class FakeDatetime:
            @staticmethod
            def now(tz=None):
                return FakeNow()

        def run_checked(cmd, *, cwd):
            # cmd[0] is the multica binary; cmd[1:3] names the command.
            if cmd[1:3] == ["issue", "cancel-task"]:
                recorder.steps.append(
                    {"step": "cancel_task", "run_id": cmd[3], "issue_id": cmd[5]}
                )
            elif cmd[1:3] == ["issue", "assign"]:
                recorder.steps.append({"step": "unassign", "issue_key": cmd[3]})
            else:
                raise RuntimeError(f"unplanned command: {cmd}")

        def set_issue_metadata(multica_bin, cwd, issue_key, key, value):
            recorder.steps.append(
                {"step": "metadata_set", "issue_key": issue_key, "key": key, "value": value}
            )

        def add_issue_comment(multica_bin, cwd, issue_key, body):
            recorder.steps.append(
                {"step": "comment_add", "issue_key": issue_key, "body": body}
            )

        module.datetime = FakeDatetime
        module.run_checked = run_checked
        module.set_issue_metadata = set_issue_metadata
        module.add_issue_comment = add_issue_comment


def pairs_to_dict(pairs):
    return dict((key, value) for key, value in (pairs or []))


def apply(module, request, recorder):
    return module.apply_operator_note(
        "multica",
        Path("."),
        request["issue"],
        kind=request["kind"],
        body=request["body"],
        source=request["source"],
        visible_comment=request["visible_comment"],
        unassign_first=request["unassign_first"],
        run_json=lambda cmd, cwd: request.get("runs"),
        extra_metadata=pairs_to_dict(request.get("extra_metadata")) or None,
        extra_visible_lines=request.get("extra_visible_lines"),
    )


def output_for(module, request):
    op = request["op"]
    recorder = Recorder(module, request.get("generated_at", ""))
    if op == "issue_has_assignee":
        return {"has_assignee": module.issue_has_assignee(request["issue"])}
    if op == "visible_comment_allowed":
        allowed, reason = module.visible_comment_allowed(
            request["issue"], unassign_first=request["unassign_first"]
        )
        return {"allowed": allowed, "reason": reason}
    if op == "format_operator_note_visible_comment":
        return {
            "comment": module.format_operator_note_visible_comment(
                kind=request["kind"],
                body=request["body"],
                source=request["source"],
                generated_at=request["generated_at"],
                extra_lines=request.get("extra_lines"),
            )
        }
    if op == "record_operator_note_metadata":
        module.record_operator_note_metadata(
            "multica",
            Path("."),
            "ISSUE",
            kind=request["kind"],
            body=request["body"],
            source=request["source"],
            generated_at=request["generated_at"],
            extra_metadata=pairs_to_dict(request.get("extra_metadata")) or None,
        )
        return {"metadata": [[s["key"], s["value"]] for s in recorder.steps]}
    if op == "cancel_non_terminal_runs":
        cancelled = module.cancel_non_terminal_runs(
            "multica", Path("."), "ISSUE", "ISSUE", lambda cmd, cwd: request.get("runs")
        )
        return {"cancelled_runs": cancelled}
    if op == "apply_operator_note":
        return apply(module, request, recorder)
    if op == "plan_operator_note":
        result = apply(module, request, recorder)
        return {"result": result, "steps": recorder.steps}
    raise RuntimeError(f"unknown op: {op}")


def safe_output_for(module, request):
    try:
        return output_for(module, request)
    except (ValueError, RuntimeError, AttributeError, TypeError) as exc:
        return {"error": {"kind": "failed", "message": str(exc)}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's operator_note_common.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = safe_output_for(module, request)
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
