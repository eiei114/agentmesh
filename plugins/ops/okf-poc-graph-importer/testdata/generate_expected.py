"""Generate parity outputs from the owner vault's okf_poc_graph_importer.py.

Each `<name>.input.json` is a stdio request with an `op` field. This script
calls the matching Python function directly and writes `<name>.expected.json`.
It never runs a Multica command, never touches the vault's `mise` pin and never
reads the real vault: every op that needs files runs against a temporary
synthetic root that holds only the request's `bundle_files` (under `bundle/`,
or under the request's `bundle_path` for `graph_payload`) and `source_files`.
Files are written as raw UTF-8 bytes, so CRLF text reaches Python unchanged.

An `ImportError` becomes the kit's `failed` error document with the Python
message. The one message that names a path (`OKF bundle index.md not found:`)
carries the temporary path in Python; it is rewritten to the bundle label
`index.md`, which is what the port reports.

Functions with a filesystem or CLI side (`parse_generated_at`, `posix_path`,
`path_for_artifact`, `resolve_under_root`, `write_json`, the evaluation and
report functions and the CLI) are not exercised.

Bundle and source paths in fixtures are lowercase POSIX paths. Python's
`Path` ordering and existence checks are case-insensitive on Windows and
case-sensitive elsewhere; lowercase names make the expectations identical on
both.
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
    / "okf_poc_graph_importer.py"
)


def load_module(path):
    # The importer imports its siblings (exporter, artifact and decision
    # contracts) from its own directory.
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("okf_poc_graph_importer", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def write_files(root, files):
    for relative, content in (files or {}).items():
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content.encode("utf-8"))


def node_from_dict(module, data):
    fields = {field.name for field in dataclasses.fields(module.Node)}
    values = {key: value for key, value in data.items() if key in fields}
    values["supersedes"] = tuple(values.get("supersedes") or ())
    return module.Node(**values)


def edge_from_dict(module, data):
    return module.Edge(**data)


def dump(value):
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return dataclasses.asdict(value)
    if isinstance(value, (list, tuple)):
        return [dump(item) for item in value]
    return value


def lookups(module, nodes):
    by_bundle = {node.bundle_path: node for node in nodes}
    by_source = {module.normalize_bundle_rel(node.source_path): node for node in nodes}
    return by_bundle, by_source


def output_for(module, request, scratch):
    op = request["op"]
    root = Path(scratch).resolve()
    bundle = root / "bundle"
    bundle.mkdir(parents=True, exist_ok=True)
    generated_at = request.get("generated_at", "")
    if op == "graph_payload":
        bundle = root / request["bundle_path"]
        bundle.mkdir(parents=True, exist_ok=True)
    write_files(bundle, request.get("bundle_files"))
    write_files(root, request.get("source_files"))
    nodes = [node_from_dict(module, item) for item in request.get("nodes", [])]
    try:
        if op == "graph_payload":
            kwargs = {"graph_schema": request.get("graph_schema", "v1")}
            kwargs["namespace"] = request.get("namespace")
            kwargs["sensitivity"] = request.get("sensitivity")
            return module.graph_payload(root, Path(request["bundle_path"]), generated_at, **kwargs)
        if op == "sha256_bytes":
            return module.sha256_bytes(request["text"].encode("utf-8"))
        if op == "yaml_unquote":
            return module.yaml_unquote(request["value"])
        if op == "split_frontmatter":
            return list(module.split_frontmatter(request["text"], request["rel_path"]))
        if op == "parse_frontmatter_block":
            return module.parse_frontmatter_block(request["frontmatter"])
        if op == "resolve_bundle_link":
            return module.resolve_bundle_link(bundle, request["from_rel"], request["href"])
        if op == "normalize_bundle_rel":
            return module.normalize_bundle_rel(request["rel"])
        if op == "extract_index_concept_paths":
            paths, warnings = module.extract_index_concept_paths(bundle)
            return [paths, dump(warnings)]
        if op == "node_from_concept":
            return dump(module.node_from_concept(bundle, request["bundle_rel"]))
        if op == "verify_source_hashes":
            return dump(module.verify_source_hashes(root, nodes))
        if op == "relation_from_context":
            return module.relation_from_context(
                request["context"], request.get("fallback") or "references"
            )
        if op == "node_serves_default":
            return module.node_serves_default(request["node"])
        if op == "metadata_values":
            return list(module.metadata_values(request["value"]))
        if op == "resolve_metadata_target":
            by_bundle, by_source = lookups(module, nodes)
            found = module.resolve_metadata_target(
                bundle, request["raw_target"], by_bundle, by_source
            )
            return dump(found) if found is not None else None
        if op == "edge_id_for":
            return module.edge_id_for(
                request["from_id"],
                request["to_id"],
                request["relation_type"],
                request["source_path"],
                request.get("evidence_anchor"),
            )
        if op == "make_edge":
            return dump(
                module.make_edge(
                    request["from_id"],
                    request["to_id"],
                    request["relation_type"],
                    request["source_path"],
                    request["source_hash"],
                    request.get("evidence_anchor"),
                    request["generated_at"],
                )
            )
        if op in ("extract_frontmatter_link_edges", "extract_markdown_link_edges"):
            node = node_from_dict(module, request["node"])
            by_bundle, by_source = lookups(module, nodes)
            if op == "extract_frontmatter_link_edges":
                edges, warnings = module.extract_frontmatter_link_edges(
                    bundle, node, generated_at, by_bundle, by_source
                )
            else:
                edges, warnings = module.extract_markdown_link_edges(
                    bundle, node, generated_at, by_bundle
                )
            return [dump(edges), dump(warnings)]
        if op == "extract_index_edges":
            by_bundle, _ = lookups(module, nodes)
            index_node, edges, warnings = module.extract_index_edges(
                bundle, generated_at, by_bundle
            )
            return [dump(index_node), dump(edges), dump(warnings)]
        if op == "dedupe_edges":
            edges = [edge_from_dict(module, item) for item in request["edges"]]
            return dump(module.dedupe_edges(edges))
        if op == "validate_edge_safety":
            edges = [edge_from_dict(module, item) for item in request["edges"]]
            return module.validate_edge_safety(edges)
        if op == "bundle_hash":
            return module.bundle_hash(bundle)
        if op == "normalize_generated_at_for_hash":
            return module.normalize_generated_at_for_hash(request["value"])
        if op == "normalized_payload_hash":
            return module.normalized_payload_hash(request["payload"])
    except module.ImportError as error:
        message = str(error).replace(str(bundle / "index.md"), "index.md")
        return {"error": {"kind": "failed", "message": message}}
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's okf_poc_graph_importer.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        name = input_path.name.removesuffix(".input.json")
        request = json.loads(input_path.read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory() as scratch:
            output = output_for(module, request, scratch)
        expected_path = input_path.with_name(name + ".expected.json")
        expected_path.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected_path.name}")


if __name__ == "__main__":
    main()
