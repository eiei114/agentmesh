"""Generate parity outputs from the owner vault's vault_evidence_router.py.

Each `<name>.input.json` is a stdio request with an `op` field (`classify`,
`build_compile_command` or `evaluate_route`). This script calls the matching
Python function directly and writes `<name>.expected.json`.

- `classify` calls `classify_query`.
- `build_compile_command` calls `build_compile_command` with `PurePosixPath`
  values, so the synthetic root never touches the file system and the output
  does not depend on the host OS.
- `evaluate_route` calls `route_query` against a temporary synthetic vault root
  with a fake runner. The temp root holds the contract file only when the input
  says `contract_exists`; the executable is `agentmesh-test` when the input says
  `agentmesh_available` and empty otherwise; the fake runner returns the
  recorded `runner` outcome. No real `agentmesh` process ever runs and no query
  is read from a real vault.
"""

import argparse
import importlib.util
import json
import subprocess
import sys
import tempfile
from pathlib import PurePosixPath, Path

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SOURCE = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
    / "vault_evidence_router.py"
)


def load_module(path):
    # The module imports its sibling `mise_tools`.
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("vault_evidence_router", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def fake_runner_for(outcome):
    def runner(command, **kwargs):
        if outcome is None:
            raise RuntimeError("fixture reached the runner without a runner outcome")
        kind = outcome["outcome"]
        if kind == "timeout":
            raise subprocess.TimeoutExpired(command, 35)
        if kind == "start_failed":
            raise FileNotFoundError("synthetic start failure")
        return subprocess.CompletedProcess(
            command,
            outcome["returncode"],
            stdout=outcome.get("stdout") or "",
            stderr="",
        )

    return runner


def evaluate_route(module, request):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        if request.get("contract_exists"):
            contract = root / module.CONTRACT_PATH
            contract.parent.mkdir(parents=True)
            contract.write_text("synthetic contract", encoding="utf-8")
        return module.route_query(
            request["query"],
            root=root,
            force_kind=request.get("force_kind"),
            executable="agentmesh-test" if request.get("agentmesh_available") else "",
            runner=fake_runner_for(request.get("runner")),
        )


def output_for(module, request):
    op = request["op"]
    if op == "classify":
        return module.classify_query(request["query"]).__dict__
    if op == "build_compile_command":
        return module.build_compile_command(
            request["executable"],
            PurePosixPath(request["root"]),
            PurePosixPath(request["query_path"]),
            request["kind"],
            request.get("namespace", module.DEFAULT_NAMESPACE),
        )
    if op == "evaluate_route":
        return evaluate_route(module, request)
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's vault_evidence_router.py",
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
