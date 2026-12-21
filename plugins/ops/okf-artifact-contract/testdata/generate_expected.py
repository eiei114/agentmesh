"""Generate parity outputs from the owner vault's okf_artifact_contract.py.

Each `<name>.input.json` is a stdio request with an `op` field (`sha256_bytes`,
`normalize_path`, `canonical_graph_payload`, `normalized_graph_hash` or
`validate_graph`). This script calls the matching Python function directly and
writes `<name>.expected.json`. It never runs a Multica command, never touches
the vault's `mise` pin and never reads the real vault: `validate_graph` runs
against a temporary synthetic root that holds only the request's
`source_files`. `load_graph` and `atomic_write_json` are not exercised.

An `ArtifactContractError` becomes the kit's `failed` error document with the
message `"<code>: <message>"`.

Fixtures named `validate-windows-*` pin how pathlib on Windows classifies
leading-slash and drive-letter paths, which differs on POSIX. The script
regenerates them only on Windows and leaves them untouched elsewhere.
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
    / "okf_artifact_contract.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("okf_artifact_contract", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def validate(module, request):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        for relative, content in request.get("source_files", {}).items():
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content.encode("utf-8"))
        return module.validate_graph(
            root, request["graph"], require_v2=request.get("require_v2", True)
        )


def output_for(module, request):
    op = request["op"]
    try:
        if op == "sha256_bytes":
            return {"sha256": module.sha256_bytes(request["text"].encode("utf-8"))}
        if op == "normalize_path":
            return {"path": module.normalize_path(request["path"])}
        if op == "canonical_graph_payload":
            return module.canonical_graph_payload(request["graph"])
        if op == "normalized_graph_hash":
            return {"hash": module.normalized_graph_hash(request["graph"])}
        if op == "validate_graph":
            return validate(module, request)
    except module.ArtifactContractError as error:
        return {
            "error": {
                "kind": "failed",
                "message": f"{error.code}: {error.message}",
            }
        }
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's okf_artifact_contract.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        name = input_path.name.removesuffix(".input.json")
        if name.startswith("validate-windows-") and sys.platform != "win32":
            print(f"skipped {name} (Windows pathlib semantics)")
            continue
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = output_for(module, request)
        expected_path = input_path.with_name(name + ".expected.json")
        expected_path.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected_path.name}")


if __name__ == "__main__":
    main()
