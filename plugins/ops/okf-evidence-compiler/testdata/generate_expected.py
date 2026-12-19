"""Generate parity outputs from the owner vault's okf_evidence_compiler.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`.
An `EvidenceCompilerError` becomes the Python CLI body
`{"ok": false, "error": {"code", "problem", "cause", "fix"}}`. Every note,
contract and graph is written to a throwaway temporary directory. The script
never runs a Multica command, never runs qmd, never runs the vault's `mise`
pin and writes only the expectation files.

The Python module reads a clock and a directory; this script replaces both with
the inputs the Rust crate receives:

- `time.monotonic` / `time.strftime` are faked, so `generated_at` and
  `duration_ms` are the request's values and `deadline_after_sources` makes
  the hard deadline pass after that many sources were examined.
- `discover_qmd` returns the request's `discovery` when it has an `error` key
  (an absent `error` key means `discovery_override`, as in the vault tests).

A string value `{"$repeat": [unit, times]}` anywhere in an input stands for
`unit * times`; it keeps the oversize cases small on disk.
"""

import argparse
import contextlib
import importlib
import json
import sys
import tempfile
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SCRIPTS = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
)


def expand(value):
    if isinstance(value, dict):
        if list(value) == ["$repeat"]:
            unit, times = value["$repeat"]
            return unit * times
        return {key: expand(item) for key, item in value.items()}
    if isinstance(value, list):
        return [expand(item) for item in value]
    return value


def load_modules(scripts):
    sys.path.insert(0, str(scripts))
    compiler = importlib.import_module("okf_evidence_compiler")
    return compiler


def error_body(exc):
    return {
        "ok": False,
        "error": {
            "code": exc.code,
            "problem": exc.message,
            "cause": exc.code,
            "fix": exc.fix,
        },
    }


def contract_json(contract):
    return {
        "namespaces": {name: list(roots) for name, roots in contract.namespaces.items()},
        "default_sensitivity": dict(contract.default_sensitivity),
        "restricted_fragments": list(contract.restricted_fragments),
        "evaluation_source": contract.evaluation_source,
        "fixture_ids": list(contract.fixture_ids),
        "agent_run_ids": sorted(contract.agent_run_ids),
    }


def load_contract_text(compiler, text, directory):
    path = Path(directory) / "contract.md"
    path.write_bytes(text.encode("utf-8"))
    return compiler.load_contract(path)


def contract_for(compiler, request, directory):
    if "contract_text" in request:
        return load_contract_text(compiler, request["contract_text"], directory)
    value = request["contract"]
    return compiler.Contract(
        {name: tuple(roots) for name, roots in value["namespaces"].items()},
        dict(value["default_sensitivity"]),
        tuple(value["restricted_fragments"]),
        value["evaluation_source"],
        tuple(value["fixture_ids"]),
        frozenset(value["agent_run_ids"]),
    )


def request_for(compiler, value):
    return compiler.Request(**value)


def write_notes(root, notes):
    for note in notes:
        path = Path(root) / note["path"]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(note["text"].encode("utf-8"))


class FakeTime:
    """Deterministic stand-in for the `time` module the compiler imports."""

    def __init__(self, generated_at, duration_ms, expired_at_start):
        self.generated_at = generated_at
        self.duration_ms = duration_ms
        self.expired = expired_at_start
        self.calls = 0
        self.final_call = None

    def monotonic(self):
        self.calls += 1
        if self.final_call is not None and self.calls == self.final_call:
            return (self.duration_ms + 0.5) / 1000
        if self.calls == 1:
            return 0.0
        return 1e6 if self.expired else 0.0

    def gmtime(self):
        return None

    def strftime(self, fmt, value=None):
        return self.generated_at


def run_compile(compiler, request, directory):
    root = Path(directory)
    contract = contract_for(compiler, request, directory)
    write_notes(root, request["notes"])
    graph_path = None
    if request.get("graph") is not None:
        graph_path = Path("graph.json")
        (root / graph_path).write_text(json.dumps(request["graph"]), encoding="utf-8")
    discovery = request.get("discovery")
    override = None
    discover_result = None
    if discovery is not None:
        if "error" in discovery:
            discover_result = (
                list(discovery["seeds"]),
                discovery["error"],
                list(discovery.get("reason_codes", [])),
            )
        else:
            override = list(discovery["seeds"])
    deadline_after = request.get("deadline_after_sources")
    packet_request = request_for(compiler, request["request"])

    def attempt(final_call):
        fake = FakeTime(request["generated_at"], request["duration_ms"], deadline_after == 0)
        fake.final_call = final_call
        original_time = compiler.time
        original_evidence = compiler._evidence
        original_discover = compiler.discover_qmd
        examined = {"count": 0}

        def counted(*args, **kwargs):
            try:
                return original_evidence(*args, **kwargs)
            finally:
                examined["count"] += 1
                if deadline_after is not None and examined["count"] >= deadline_after:
                    fake.expired = True

        compiler.time = fake
        compiler._evidence = counted
        if discover_result is not None:
            compiler.discover_qmd = lambda *args, **kwargs: discover_result
        try:
            packet = compiler.compile_packet(
                root, contract, packet_request, graph_path, discovery_override=override
            )
        finally:
            compiler.time = original_time
            compiler._evidence = original_evidence
            compiler.discover_qmd = original_discover
        return packet, fake.calls

    # The last `monotonic()` call computes `duration_ms`; learn its number first.
    _, calls = attempt(None)
    packet, _ = attempt(calls)
    return packet


def output_for(compiler, request, directory):
    op = request["op"]
    try:
        if op == "load_contract":
            return contract_json(load_contract_text(compiler, request["text"], directory))
        contract = contract_for(compiler, request, directory) if (
            "contract" in request or "contract_text" in request
        ) else None
        if op == "validate_request":
            compiler.validate_request(request_for(compiler, request["request"]), contract)
            return {"ok": True}
        if op == "qmd_path":
            return {"path": compiler.qmd_path(request["value"])}
        if op == "path_allowed":
            allowed, reason = compiler.path_allowed(
                request["path"], request_for(compiler, request["request"]), contract
            )
            return {"allowed": allowed, "reason": reason}
        if op == "node_serves_default":
            return compiler.node_serves_default(request["node"])
        if op == "graph_expand":
            kwargs = {key: request[key] for key in ("max_hops", "max_nodes", "fanout") if key in request}
            paths, edges, limited = compiler.graph_expand(request["graph"], request["seeds"], **kwargs)
            return {"paths": paths, "edges": edges, "limited": limited}
        if op == "manifest_scan":
            write_notes(directory, request["notes"])
            paths = compiler.manifest_scan(
                Path(directory),
                request_for(compiler, request["request"]),
                contract,
                request.get("limit", 12),
            )
            return {"paths": paths}
        if op == "split_note":
            front, headings = compiler.split_note(request["text"])
            return {"front": front, "headings": [list(item) for item in headings]}
        if op == "extract_fields":
            return compiler.extract_fields(request["kind"], request["text"])
        if op == "decision_scope_allows":
            return compiler.decision_scope_allows(request["fields"], request["scope"])
        if op == "compile_packet":
            return run_compile(compiler, request, directory)
    except compiler.EvidenceCompilerError as exc:
        return error_body(exc)
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "scripts",
        nargs="?",
        type=Path,
        default=DEFAULT_SCRIPTS,
        help="the vault's Multica-Agent-Strategy/Scripts directory",
    )
    args = parser.parse_args()
    compiler = load_modules(args.scripts.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = expand(json.loads(input_path.read_text(encoding="utf-8")))
        with tempfile.TemporaryDirectory() as directory:
            output = output_for(compiler, request, directory)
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
    with contextlib.suppress(BrokenPipeError):
        main()
