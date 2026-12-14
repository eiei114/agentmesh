#!/usr/bin/env python3
"""Generate `*.expected.json` from the vault's `import-local-issues.py`.

Run the Python implementation itself, never a re-implementation. Each
`<case>.input.json` carries the `op` and the fields the corresponding Python
function reads; this script rebuilds the same call and writes its result next to
the request. Nothing is read from the vault besides the module (and the
`task_spec_hash` helper it imports): documents, frontmatter lines, markers,
issue payloads and dependency mappings are already in the request, exactly as
the Rust port receives them.

`issue_metadata` receives `task_spec_hash` as an input field, so the request
value must be the one Python computes from `issue.normalized_source`; the
generator fails instead of writing a fixture where the two disagree.
"""
from __future__ import annotations

import argparse
import importlib.util
import io
import json
import sys
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent


def load_module(path: Path):
    spec = importlib.util.spec_from_file_location("import_local_issues", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def build_issue(importer, payload: dict):
    return importer.LocalIssue(
        path=Path(payload["path"]),
        rel_path=payload["rel_path"],
        frontmatter=payload["frontmatter"],
        body=payload["body"],
        normalized_source=payload["normalized_source"],
        source_hash=payload["source_hash"],
    )


def dispatch(importer, task_spec_hash, request: dict):
    op = request["op"]
    if op == "parse_scalar":
        return importer.parse_scalar(request["raw"])
    if op == "parse_frontmatter":
        try:
            frontmatter, lines, body = importer.parse_frontmatter(request["text"])
        except ValueError as exc:
            return {"error": {"kind": "failed", "message": str(exc)}}
        return {"frontmatter": frontmatter, "lines": lines, "body": body}
    if op == "serialize_frontmatter":
        return importer.serialize_frontmatter(request["lines"], request["markers"])
    if op == "normalized_source_for_hash":
        return importer.normalized_source_for_hash(request["lines"], request["body"])
    if op == "validate_issue":
        issue = build_issue(importer, request["issue"])
        project = importer.ManagedProject(**request["project"])
        return importer.validate_issue(issue, project)
    if op == "dependency_aliases":
        return importer.dependency_aliases(request["ref"])
    if op == "slug_for_issue":
        return importer.slug_for_issue(Path(request["path"]))
    if op == "resolve_ref":
        return importer.resolve_ref(request["mapping"], request["ref"])
    if op == "multica_status_for_issue":
        issue = build_issue(importer, request["issue"])
        return importer.multica_status_for_issue(
            issue, existing_status=request.get("existing_status")
        )
    if op == "partial_import":
        issue = build_issue(importer, request["issue"])
        return importer.partial_import(
            request["existing_issue"], issue, request["metadata"]
        )
    if op == "issue_metadata":
        payload = request["issue"]
        issue = build_issue(importer, payload)
        computed = task_spec_hash(payload["normalized_source"])
        if request.get("task_spec_hash") != computed:
            raise SystemExit(
                "issue_metadata request task_spec_hash does not match the Python "
                f"value for {payload['rel_path']}: {request.get('task_spec_hash')!r} "
                f"!= {computed!r}"
            )
        return importer.issue_metadata(
            issue,
            blocked_by_issue_ids=request["blocked_by_issue_ids"],
            blocked_by_issue_keys=request["blocked_by_issue_keys"],
        )
    if op == "metadata_value":
        return importer.metadata_value(request["value"])
    raise SystemExit(f"unknown op: {op}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="path to import-local-issues.py")
    args = parser.parse_args()

    scripts = args.module.resolve().parent
    sys.path.insert(0, str(scripts))
    importer = load_module(args.module)
    from task_spec_hash import task_spec_hash  # noqa: E402

    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    for case in cases:
        request = json.loads(case.read_text(encoding="utf-8"))
        expected = dispatch(importer, task_spec_hash, request)
        target = case.with_name(case.name.replace(".input.json", ".expected.json"))
        with io.open(target, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
    print(f"wrote {len(cases)} expected files from {args.module}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
