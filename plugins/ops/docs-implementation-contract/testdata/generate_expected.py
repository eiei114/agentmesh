"""Generate parity outputs from the owner vault's docs_implementation_contract_lint.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`;
it never runs a Multica command and never touches the vault's `mise` pin.

A contract the lint cannot parse (`ContractFormatError`) becomes the CLI's
`contract_format` payload, exactly as `main()` prints it. The `main` operation
runs the real `main()` against files written to a scratch directory, so the
payload and the process exit code are the CLI's own; the exit codes are written
to `exit-codes.json` next to the fixtures.
"""

import argparse
import contextlib
import importlib.util
import io
import json
import os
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
    / "docs_implementation_contract_lint.py"
)

DEFAULT_LABELS = {"documented": "documented", "implemented": "implemented"}


def load_module(path):
    spec = importlib.util.spec_from_file_location("docs_implementation_contract_lint", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def format_payload(exc):
    return {"ok": False, "error_code": "contract_format", "error": str(exc)}


def read_text_from_file(module, text, label):
    """Run `_load_json_or_markdown_contract` on a file named `label`.

    The label is the path in the "must be JSON or contain exactly one ..."
    message, so the file is created under that relative name in the scratch
    directory the caller already changed into.
    """
    Path(label).write_bytes(text.encode("utf-8"))
    return module.load_contract(label)


def op_main(module, request):
    """Run the real `main()` over files; return (payload, exit code)."""
    argv = ["--json"]
    for side in ("documented", "implemented"):
        text_key = f"{side}_text"
        if text_key in request:
            name = request.get(f"{side}_label") or DEFAULT_LABELS[side]
            Path(name).write_bytes(request[text_key].encode("utf-8"))
        else:
            name = f"{side}.json"
            Path(name).write_text(json.dumps(request[side]), encoding="utf-8")
        argv[:0] = [f"--{side}", name]
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = module.main(argv)
    return json.loads(out.getvalue()), code


def output_for(module, request):
    """Return (expected document, exit code or None)."""
    op = request["op"]
    try:
        if op == "normalize_contract":
            return module.normalize_contract(request["contract"]), None
        if op == "load_contract":
            label = request.get("label") or "contract"
            return read_text_from_file(module, request["text"], label), None
        if op == "lint_docs_implementation_contract":
            violations = module.lint_docs_implementation_contract(
                request["documented"], request["implemented"]
            )
            return [module._violation_dict(v) for v in violations], None
        if op == "assert_docs_implementation_contract":
            try:
                module.assert_docs_implementation_contract(
                    request["documented"], request["implemented"]
                )
            except module.DocsImplementationContractError as exc:
                return {"drift": True, "message": str(exc)}, None
            return {"drift": False, "message": None}, None
        if op == "main":
            payload, code = op_main(module, request)
            return payload, code
    except module.ContractFormatError as exc:
        return format_payload(exc), 2 if op == "main" else None
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's docs_implementation_contract_lint.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    exit_codes = {}
    with tempfile.TemporaryDirectory() as scratch:
        previous = os.getcwd()
        os.chdir(scratch)
        try:
            for input_path in sorted(TESTDATA.glob("*.input.json")):
                request = json.loads(input_path.read_text(encoding="utf-8"))
                output, code = output_for(module, request)
                name = input_path.name.removesuffix(".input.json")
                if code is not None:
                    exit_codes[name] = code
                elif isinstance(output, dict) and output.get("error_code") == "contract_format":
                    exit_codes[name] = 2
                expected_path = TESTDATA / f"{name}.expected.json"
                expected_path.write_text(
                    json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                    encoding="utf-8",
                    newline="\n",
                )
                print(f"generated {expected_path.name}")
        finally:
            os.chdir(previous)
    (TESTDATA / "exit-codes.json").write_text(
        json.dumps(exit_codes, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n"
    )
    print("generated exit-codes.json")


if __name__ == "__main__":
    main()
