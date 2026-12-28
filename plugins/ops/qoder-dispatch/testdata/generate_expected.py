"""Generate parity outputs from the owner vault's qoder-dispatch.py.

Each `<name>.input.json` is a stdio request with an `op` field (`plan`,
`off_peak`, `qoder_runs`, `qoder_result` or `paid_pools_walled`). This script
calls the matching Python function directly and writes `<name>.expected.json`.
It never runs `multica`, the module's `apply` or `main`, reads no vault
config and touches no pool-balancer state: the module's `api` callable is a
small fake built from the synthetic request.

* `plan`: the fake answers `workflow get` with `workflow_response`,
  `issue list --status todo` with `todo_response`, `issue list --assignee-id X`
  with `assignee_responses[X]`, `issue runs S` with `runs_by_source[S]` and
  `issue run-messages R` with `messages_by_run[R]`. A missing key answers
  `None`, which `rows`/`unwrap` treat as an empty response.
* `qoder_runs` and `qoder_result`: the fake answers the one call with
  `runs_response` / `messages_response`.
* `paid_pools_walled`: `state_text` is written to a temporary file and its
  path passed to the function (`null` passes a missing path).

`paid_pools_walled` is the one place where the crate follows the issue's
contract rather than Python's behaviour: a truthy `walls` that is not an
object makes Python raise an uncaught `AttributeError` (the `try` only guards
the file read and JSON parse). The generator records that outcome as `false`,
the fail-closed value the port is specified to return.
"""

import argparse
import importlib.util
import json
import sys
import tempfile
from datetime import datetime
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
    / "qoder-dispatch.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("qoder_dispatch", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def parse_now(text):
    return datetime.fromisoformat(text.replace("Z", "+00:00"))


def plan_api(request):
    def api(args):
        if args[:2] == ["workflow", "get"]:
            return request["workflow_response"]
        if args[:2] == ["issue", "list"]:
            if "--assignee-id" in args:
                return request["assignee_responses"].get(args[args.index("--assignee-id") + 1])
            return request["todo_response"]
        if args[:2] == ["issue", "runs"]:
            return request["runs_by_source"].get(args[2])
        if args[:2] == ["issue", "run-messages"]:
            return request["messages_by_run"].get(args[2])
        raise RuntimeError(f"unexpected call: {args}")

    return api


def paid_walled(module, state_text):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "state.json"
        if state_text is not None:
            path.write_bytes(state_text.encode("utf-8"))
        try:
            return module.paid_pools_walled(path)
        except AttributeError:
            # Truthy non-object `walls`: Python raises; the port fails closed.
            return False


def output_for(module, request):
    op = request["op"]
    if op == "plan":
        return module.plan(
            plan_api(request),
            request["config"],
            parse_now(request["now"]),
            request["paid_walled"],
        )
    if op == "off_peak":
        return module.off_peak(parse_now(request["now"]), request["window"])
    if op == "qoder_runs":
        return module.qoder_runs(
            lambda args: request["runs_response"], "source", set(request["agents"])
        )
    if op == "qoder_result":
        return module.qoder_result(lambda args: request["messages_response"], {"id": "run"})
    if op == "paid_pools_walled":
        return paid_walled(module, request["state_text"])
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's qoder-dispatch.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        try:
            output = output_for(module, request)
        except Exception as error:
            raise SystemExit(f"{input_path.name}: Python raised {error!r}")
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
