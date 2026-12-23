"""Generate parity outputs from the owner vault's okf_poc_exporter.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function and writes `<name>.expected.json`; an
`ExportError` becomes the kit's `{"error": {"kind": "failed", "message": ...}}`
document. File-shaped functions (`load_contract`, `note_from_path`,
`export_bundle`, `normalized_bundle_hash`) run against a temporary directory
that holds only the request's synthetic text, so nothing outside it is read or
written. It never runs a Multica command and never touches the vault's `mise`
pin.
"""

import argparse
import dataclasses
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
    / "okf_poc_exporter.py"
)


def load_module(path):
    spec = importlib.util.spec_from_file_location("okf_poc_exporter", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module registers itself while it executes.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def contract_of(okf, data):
    return okf.Contract(
        schema_version=data["schema_version"],
        include_globs=tuple(data["include_globs"]),
        exclude_globs=tuple(data["exclude_globs"]),
        type_vocabulary=tuple(data["type_vocabulary"]),
        status_vocabulary=tuple(data["status_vocabulary"]),
    )


def contract_markdown(contract):
    """Render a parsed contract back into the fenced yaml the exporter reads."""
    lines = ["```yaml", "okf_poc_contract:", f"  schema_version: {contract['schema_version']}"]
    lines.append("  allowlist:")
    for key, globs in (("include", contract["include_globs"]), ("exclude", contract["exclude_globs"])):
        lines.append(f"    {key}:")
        for glob in globs:
            lines.append(f'      - glob: "{glob}"')
    lines.append("  type_vocabulary:")
    lines.extend(f"    {name}: described" for name in contract["type_vocabulary"])
    lines.append("  status_vocabulary:")
    lines.extend(f"    - {name}" for name in contract["status_vocabulary"])
    lines.extend(["```", ""])
    return "\n".join(lines)


def write_text(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))


def note_json(note):
    data = dataclasses.asdict(note)
    data.pop("path")
    data.pop("raw_bytes")
    return data


def note_of(okf, data):
    return okf.SourceNote(
        path=Path("."),
        rel_path=data["rel_path"],
        raw_bytes=b"",
        text=data.get("text", ""),
        frontmatter=data.get("frontmatter", {}),
        body=data.get("body", ""),
        okf_type=data["okf_type"],
        title=data["title"],
        status=data["status"],
        record_status=data.get("record_status"),
        decision_kind=data.get("decision_kind"),
        recorded_by=data.get("recorded_by"),
        review_status=data.get("review_status"),
        adoption_mode=data.get("adoption_mode"),
        impact=data.get("impact"),
        source_refs=tuple(data.get("source_refs", [])),
        supersedes=tuple(data.get("supersedes", [])),
        tags=tuple(data.get("tags", [])),
        source_hash=data["source_hash"],
        okf_id=data["okf_id"],
        output_rel=data["output_rel"],
    )


def exported_of(okf, data):
    return okf.ExportedNote(
        source=note_of(okf, data["source"]),
        converted_body=data["converted_body"],
        content_hash=data["content_hash"],
        links=tuple(data.get("links", [])),
    )


def unique_sources(sources):
    unique = {}
    for item in sources:
        unique.setdefault(item["rel_path"], item["text"])
    return unique


def output_for(okf, request):
    op = request["op"]
    try:
        if op == "load_contract":
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                write_text(root / "contract.md", request["markdown"])
                contract = okf.load_contract(root, Path("contract.md"))
            return dataclasses.asdict(contract)
        if op == "parse_frontmatter":
            frontmatter, body = okf.parse_frontmatter(request["text"], request["rel_path"])
            return [frontmatter, body]
        if op == "parse_scalar":
            return okf.parse_scalar(request["value"])
        if op == "infer_type":
            return okf.infer_type(request["rel_path"], request["frontmatter"])
        if op == "normalize_status":
            return okf.normalize_status(request.get("value"), request["okf_type"])
        if op == "slugify":
            return okf.slugify(request["value"])
        if op == "path_matches":
            return okf.path_matches(request["pattern"], request["rel_path"])
        if op == "is_excluded":
            return okf.is_excluded(contract_of(okf, request["contract"]), request["rel_path"])
        if op == "is_allowed":
            return okf.is_allowed(contract_of(okf, request["contract"]), request["rel_path"])
        if op == "heading_anchor":
            return okf.heading_anchor(request["heading"])
        if op == "markdown_rel_link":
            return okf.markdown_rel_link(
                request["from_output_rel"], request["to_output_rel"], request.get("heading")
            )
        if op == "yaml_quote":
            return okf.yaml_quote(request["value"])
        if op == "yaml_list":
            return okf.yaml_list(request["items"], request.get("indent", ""))
        if op == "note_from_text":
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                write_text(root / request["rel_path"], request["text"])
                note = okf.note_from_path(
                    root, contract_of(okf, request["contract"]), request["rel_path"]
                )
            return note_json(note)
        if op == "convert_wikilinks":
            contract = contract_of(okf, request["contract"])
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                unique = unique_sources(request["sources"])
                for rel, text in unique.items():
                    write_text(root / rel, text)
                notes = [okf.note_from_path(root, contract, rel) for rel in sorted(unique)]
            by_path, by_stem = okf.build_link_maps(notes)
            source = next(note for note in notes if note.rel_path == request["rel_path"])
            body, links = okf.convert_wikilinks(source, by_path, by_stem)
            return [body, list(links)]
        if op == "plan_bundle":
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp) / "vault"
                out = Path(tmp) / "out"
                write_text(root / "contract.md", contract_markdown(request["contract"]))
                unique = unique_sources(request["sources"])
                for rel, text in unique.items():
                    write_text(root / rel, text)
                includes = None if request.get("filter_unimportant_issues") else sorted(unique)
                result = okf.export_bundle(
                    root=root,
                    contract_path=Path("contract.md"),
                    output_dir=out,
                    includes=includes,
                    generated_at=request["generated_at"],
                    clean=False,
                )
                files = {
                    path.relative_to(out).as_posix(): path.read_bytes().decode("utf-8")
                    for path in out.rglob("*")
                    if path.is_file()
                }
            return {
                "source_count": result.source_count,
                "files": files,
                "files_written": list(result.files_written),
                "normalized_bundle_hash": result.normalized_bundle_hash,
            }
        if op == "render_exported_note":
            return okf.render_exported_note(exported_of(okf, request["note"]), request["generated_at"])
        if op == "render_index":
            exported = [exported_of(okf, item) for item in request["exported"]]
            return okf.render_index(exported, request["generated_at"], contract_of(okf, request["contract"]))
        if op == "render_log":
            exported = [exported_of(okf, item) for item in request["exported"]]
            return okf.render_log(exported, request["generated_at"], contract_of(okf, request["contract"]))
        if op == "normalize_bundle_file":
            return okf.normalize_bundle_file(request["text"])
        if op == "normalized_bundle_hash":
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for rel, text in request["files"].items():
                    write_text(root / rel, text)
                return okf.normalized_bundle_hash(root)
        if op == "source_is_important_issue":
            note = request["note"]
            return okf.source_is_important_issue(
                note_of(
                    okf,
                    {
                        "rel_path": "x.md",
                        "okf_type": "Issue",
                        "title": "x",
                        "status": note["status"],
                        "frontmatter": note.get("frontmatter", {}),
                        "source_hash": "sha256:0",
                        "okf_id": "x",
                        "output_rel": "x.md",
                    },
                )
            )
    except okf.ExportError as exc:
        return {"error": {"kind": "failed", "message": str(exc)}}
    except ValueError as exc:
        # `PurePosixPath("").with_suffix("")` raises ValueError in Python; the
        # port reports the same message as a failed document.
        return {"error": {"kind": "failed", "message": str(exc)}}
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's okf_poc_exporter.py",
    )
    args = parser.parse_args()
    okf = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = output_for(okf, request)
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
