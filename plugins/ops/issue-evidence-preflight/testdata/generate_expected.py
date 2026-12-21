"""Generate parity outputs from the owner vault's issue_evidence_preflight_common.py.

Each `<name>.input.json` is a stdio request with an `op` field (`evaluate`,
`extract_references`, `split_hints`, `symbols`, `blocker_state`,
`finalize_failure` or `format_comment`). This script calls the matching Python
function and writes `<name>.expected.json`.

- `extract_references` calls `extract_evidence_repo_path_references` (mode
  `evidence`, the default) or `extract_repo_path_references` (mode `text`).
- `symbols` calls `symbols_from_text` (mode `text`, the default) or
  `acceptance_symbols` (mode `acceptance`).
- `split_hints`, `blocker_state`, `finalize_failure` and `format_comment` call
  `categorize_split_hints`, `blocker_state`, `finalize_failure` and
  `format_preflight_comment`.
- `evaluate` calls `evaluate_issue_evidence` against a temporary synthetic
  workspace that the generator builds from the request's `evidence_facts`
  (files for `existing_paths`, a referrer file for every existing `.svelte`
  path that is not in `orphaned_paths`, a successor file for every
  `rename_map` entry whose content satisfies the acceptance section exactly
  when `implements_acceptance` is true). The vault wrapper's source lookup is
  replaced by the request's `text` and `source`, and the temporary workspace
  path is mapped back to the request's synthetic `workspace_path`. The Multica
  CLI, the dispatch receipt and the real vault are never touched.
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
    / "issue_evidence_preflight_common.py"
)


def load_module(path):
    # The module imports its siblings `autopilot_common`,
    # `managed_projects_registry` and `repo_identity`.
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("issue_evidence_preflight_common", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def write_file(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def materialize(module, workspace, text, facts):
    """Build the synthetic workspace that the request's facts describe."""
    workspace.mkdir(parents=True)
    orphaned = set(facts.get("orphaned_paths") or [])
    for index, ref in enumerate(facts.get("existing_paths") or []):
        write_file(workspace / ref, "placeholder\n")
        if ref.lower().endswith(".svelte") and ref not in orphaned:
            write_file(workspace / f"_referrer_{index}.ts", f"import '{Path(ref).name}';\n")
    acceptance = module.extract_acceptance_section(text)
    symbols = module.symbols_from_text(acceptance)
    for entry in (facts.get("rename_map") or {}).values():
        if entry["implements_acceptance"]:
            content = " ".join(symbols + list(module.IMPLEMENTATION_MARKERS)) + "\n"
        else:
            content = "placeholder\n"
        write_file(workspace / entry["to"], content)


def evaluate(module, request):
    from managed_projects_registry import ManagedProject

    text, source = request["text"], request["source"]
    facts = request.get("evidence_facts") or {}
    with tempfile.TemporaryDirectory() as directory:
        vault_root = Path(directory)
        project = None
        workspace = None
        wrapper_path = None
        if request["project"] is not None:
            wrapper_path = request["project"]["workspace_path"]
            workspace_text = ""
            if wrapper_path is not None:
                workspace = vault_root / "workspace"
                workspace_text = str(workspace)
                if facts.get("workspace_exists"):
                    materialize(module, workspace, text, facts)
            project = ManagedProject(
                key=request["project"]["project_key"],
                multica_project_id="id",
                project_name="Synthetic",
                workspace_path=workspace_text,
                status="planned",
                priority="none",
                lead="Synthetic",
                notes="",
                obsidian_project_path="4_Project/Synthetic",
                local_issue_dir="4_Project/Synthetic/Issues",
                local_issue_glob="*.md",
                import_enabled=True,
            )
        module.resolve_issue_source_text = lambda issue, root: (text, source)
        result = module.evaluate_issue_evidence(
            request["issue"],
            vault_root,
            project,
            status_by_id=dict(request.get("status_by_id") or {}),
        )
        if result["workspace_path"] is not None:
            assert result["workspace_path"] == str(workspace), result["workspace_path"]
            result["workspace_path"] = wrapper_path
        return result


def output_for(module, request):
    op = request["op"]
    if op == "evaluate":
        return evaluate(module, request)
    if op == "extract_references":
        if request.get("mode") == "text":
            return module.extract_repo_path_references(request["text"])
        return module.extract_evidence_repo_path_references(request["text"])
    if op == "split_hints":
        return module.categorize_split_hints(request["missing_paths"])
    if op == "symbols":
        if request.get("mode") == "acceptance":
            return module.acceptance_symbols(request["text"])
        return module.symbols_from_text(request["text"])
    if op == "blocker_state":
        return module.blocker_state(request["issue"], dict(request.get("status_by_id") or {}))
    if op == "finalize_failure":
        return module.finalize_failure(
            dict(request["result"]),
            reason_code=request["reason_code"],
            blocker=request["blocker"],
            missing_paths=request.get("missing_paths"),
            renamed_surfaces=request.get("renamed_surfaces"),
        )
    if op == "format_comment":
        return module.format_preflight_comment(request["finding"])
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's issue_evidence_preflight_common.py",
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
    print(f"generated {len(list(TESTDATA.glob('*.input.json')))} expected files")


if __name__ == "__main__":
    main()
