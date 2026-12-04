"""Generate synthetic parity fixtures by executing only the snapshot helpers.

The generator imports nothing but `backlog_promoter_snapshot_common.py`; no
controller, selector, capture or Multica call runs. Every expected file is the
module's own return value (or its `SnapshotError` message) for the matching
input, so a Rust `content_hash` that differs from Python fails the suite.
"""

import argparse
import importlib.util
import json
import tempfile
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

ERROR_KIND = "failed"


def load_module(path):
    spec = importlib.util.spec_from_file_location("backlog_promoter_snapshot_common", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def base_snapshot(mod):
    """Synthetic snapshot v0 document, assembled with the Python helpers."""
    snapshot = mod.build_snapshot_skeleton(
        captured_at_utc="2026-07-15T03:00:00+00:00",
        captured_at_jst="2026-07-15T12:00:00+09:00",
        now_jst="2026-07-15T12:00:00+09:00",
    )
    snapshot["managed_projects"] = [
        {
            "project_key": "agentmesh",
            "multica_project_id": "00000000-0000-4000-8000-000000000001",
            "project_name": "AgentMesh",
            "status": "active",
        },
        {
            "project_key": "backlog",
            "multica_project_id": "00000000-0000-4000-8000-000000000002",
            "project_name": "Backlog",
            "status": "paused",
        },
    ]
    snapshot["issues"] = [
        {
            "id": "iss_snap_2",
            "identifier": "AM-202",
            "status": "todo",
            "title": "second candidate",
            "metadata": {"work_owner": "ai", "task_kind": "implementation"},
        },
        {
            "id": "iss_snap_1",
            "identifier": "AM-201",
            "status": "backlog",
            "title": "first candidate",
            "metadata": {"work_owner": "ai"},
        },
        {
            "id": "iss_snap_3",
            "identifier": "AM-200",
            "status": "backlog",
            "title": "third candidate",
            "metadata": {"work_owner": "human"},
        },
    ]
    snapshot["dependency_status_by_id"] = {"iss_snap_9": "blocked"}
    snapshot["issue_run_presence"] = {
        "AM-200": {
            "has_active_or_queued_run": False,
            "latest_run_status": None,
            "active_run_count": 0,
            "queued_run_count": 3,
        },
        "AM-201": {
            "has_active_or_queued_run": False,
            "latest_run_status": "succeeded",
            "active_run_count": 0,
            "queued_run_count": 0,
        },
        "AM-202": {
            "has_active_or_queued_run": True,
            "latest_run_status": "running",
            "active_run_count": 1,
            "queued_run_count": 0,
        },
    }
    snapshot["evidence_preflight_by_issue_id"] = {
        "iss_snap_1": {"ok": True, "reason_code": "no_repo_references"},
        "iss_snap_2": {"ok": False, "reason_code": "missing_repo"},
    }
    snapshot["scan_metrics"] = {"issues_scanned": 3}
    return snapshot


def reverse_keys(value):
    """Same semantic document with object keys in a different insertion order."""
    if isinstance(value, dict):
        return {key: reverse_keys(value[key]) for key in reversed(list(value))}
    if isinstance(value, list):
        return [reverse_keys(item) for item in value]
    return value


def snapshot_error(call):
    """Run `call` and return the wire document for its SnapshotError."""
    try:
        call()
    except Exception as exc:  # noqa: BLE001 - the module only raises SnapshotError here
        assert isinstance(exc, ValueError), exc
        return {"error": {"kind": ERROR_KIND, "message": str(exc)}}
    raise SystemExit("expected the Python helper to raise SnapshotError")


def load_case(mod, data, snapshot_path="snapshot.json", allow_error=False, allow_truncated=False):
    """Call `load_snapshot_file` on bytes handed in by the caller."""
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / snapshot_path
        path.write_bytes(data.encode("utf-8"))
        try:
            snapshot, meta = mod.load_snapshot_file(
                path, allow_error=allow_error, allow_truncated=allow_truncated
            )
        except mod.SnapshotError as exc:
            return {"error": {"kind": ERROR_KIND, "message": str(exc)}}
    meta = dict(meta)
    meta["snapshot_path"] = snapshot_path
    return {"snapshot": snapshot, "hash_meta": meta}


def write_case(mod, snapshot, snapshot_path="snapshot.json"):
    """Call `write_canonical_snapshot` and return the bytes the caller must write."""
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / snapshot_path
        normalized = mod.apply_issue_limits(snapshot)
        meta = mod.write_canonical_snapshot(path, snapshot)
        payload = path.read_bytes()
    meta = dict(meta)
    meta["snapshot_path"] = snapshot_path
    return {
        "snapshot": normalized,
        "payload": payload.decode("utf-8"),
        "hash_meta": meta,
    }


def cases(mod):
    base = base_snapshot(mod)
    skeleton = mod.build_snapshot_skeleton(
        captured_at_utc="2026-07-15T03:00:00+00:00",
        captured_at_jst="2026-07-15T12:00:00+09:00",
        now_jst="2026-07-15T12:00:00+09:00",
    )

    # canonical_json_bytes: exact byte spelling of Python's dumps settings.
    yield (
        "canonical-json-nested",
        {"op": "canonical_json_bytes", "value": {"b": [1, True, None], "a": {"z": 0, "m": "x"}}},
        mod.canonical_json_bytes({"b": [1, True, None], "a": {"z": 0, "m": "x"}}).decode("utf-8"),
    )
    yield (
        "canonical-json-non-ascii",
        {"op": "canonical_json_bytes", "value": {"title": "雪の日", "note": "ASCII と非ASCII"}},
        mod.canonical_json_bytes({"title": "雪の日", "note": "ASCII と非ASCII"}).decode("utf-8"),
    )
    yield (
        "canonical-json-control-chars",
        {"op": "canonical_json_bytes", "value": {"k": "a\tb\nc\u0001d\"e\\f"}},
        mod.canonical_json_bytes({"k": "a\tb\nc\u0001d\"e\\f"}).decode("utf-8"),
    )
    yield (
        "canonical-json-simple-floats",
        {"op": "canonical_json_bytes", "value": {"small": 0.5, "whole": 1.0, "neg": -2.25}},
        mod.canonical_json_bytes({"small": 0.5, "whole": 1.0, "neg": -2.25}).decode("utf-8"),
    )

    # Hashing.
    yield ("sha256-hex-empty", {"op": "sha256_hex", "data": ""}, mod.sha256_hex(b""))
    yield (
        "sha256-hex-utf8",
        {"op": "sha256_hex", "data": "雪\n"},
        mod.sha256_hex("雪\n".encode("utf-8")),
    )
    snapshot_text = mod.canonical_json_bytes(base).decode("utf-8")
    yield (
        "raw-file-hash",
        {"op": "raw_file_hash", "data": snapshot_text + "\n"},
        mod.sha256_hex((snapshot_text + "\n").encode("utf-8")),
    )
    yield (
        "content-hash",
        {"op": "content_hash", "snapshot": base},
        mod.content_hash(base),
    )
    yield (
        "content-hash-reordered",
        {"op": "content_hash", "snapshot": reverse_keys(base)},
        mod.content_hash(reverse_keys(base)),
    )
    non_ascii = base_snapshot(mod)
    non_ascii["issues"][0]["title"] = "雪の日 候補"
    non_ascii["issues"][0]["description"] = "非ASCII ✓ の説明"
    yield (
        "content-hash-non-ascii",
        {"op": "content_hash", "snapshot": non_ascii},
        mod.content_hash(non_ascii),
    )

    # Ordering helpers.
    yield (
        "sort-issues",
        {
            "op": "sort_issues",
            "issues": [
                {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
                {"id": "iss_c", "identifier": "AM-1", "status": "backlog"},
                {"id": "iss_a", "identifier": "AM-1", "status": "backlog"},
                {"id": "iss_d", "status": "backlog", "identifier": None},
                {"status": "todo", "id": "iss_e"},
            ],
        },
        mod.sort_issues(
            [
                {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
                {"id": "iss_c", "identifier": "AM-1", "status": "backlog"},
                {"id": "iss_a", "identifier": "AM-1", "status": "backlog"},
                {"id": "iss_d", "status": "backlog", "identifier": None},
                {"status": "todo", "id": "iss_e"},
            ]
        ),
    )
    projects = [
        {"project_key": "zeta", "status": "active"},
        {"project_key": "alpha", "status": "paused"},
        {"status": "active"},
        {"project_key": "beta", "status": "active"},
    ]
    yield (
        "sort-managed-projects",
        {"op": "sort_managed_projects", "projects": projects},
        mod.sort_managed_projects(projects),
    )

    # Limits skeleton.
    yield ("empty-limits-default", {"op": "empty_limits"}, mod.empty_limits())
    yield (
        "empty-limits-custom",
        {"op": "empty_limits", "max_issues": 5, "max_bytes": 4096},
        mod.empty_limits(max_issues=5, max_bytes=4096),
    )
    yield (
        "build-skeleton",
        {
            "op": "build_snapshot_skeleton",
            "captured_at_utc": "2026-07-15T03:00:00+00:00",
            "captured_at_jst": "2026-07-15T12:00:00+09:00",
            "now_jst": "2026-07-15T12:00:00+09:00",
            "max_issues": 10,
            "max_bytes": 8192,
        },
        mod.build_snapshot_skeleton(
            captured_at_utc="2026-07-15T03:00:00+00:00",
            captured_at_jst="2026-07-15T12:00:00+09:00",
            now_jst="2026-07-15T12:00:00+09:00",
            max_issues=10,
            max_bytes=8192,
        ),
    )

    # apply_issue_limits: caps, reasons and bounds.
    issue_cap = {
        "limits": {"max_issues": 2},
        "issues": [
            {"id": "iss_c", "identifier": "AM-3", "status": "todo"},
            {"id": "iss_a", "identifier": "AM-1", "status": "backlog"},
            {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
        ],
        "managed_projects": [
            {"project_key": "zeta"},
            {"project_key": "alpha"},
        ],
    }
    yield (
        "apply-limits-issue-cap",
        {"op": "apply_issue_limits", "snapshot": issue_cap},
        mod.apply_issue_limits(issue_cap),
    )
    byte_padding = "ab" * 700
    byte_cap = {
        "limits": {"max_issues": 200, "max_bytes": 1024},
        "issues": [{"id": "iss_a", "identifier": "AM-1", "status": "backlog"}],
        "scan_metrics": {"note": byte_padding},
    }
    yield (
        "apply-limits-byte-cap",
        {"op": "apply_issue_limits", "snapshot": byte_cap},
        mod.apply_issue_limits(byte_cap),
    )
    both_caps = {
        "limits": {"max_issues": 1, "max_bytes": 1024},
        "issues": [
            {"id": "iss_a", "identifier": "AM-1", "status": "backlog", "title": byte_padding},
            {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
        ],
    }
    yield (
        "apply-limits-both-caps",
        {"op": "apply_issue_limits", "snapshot": both_caps},
        mod.apply_issue_limits(both_caps),
    )
    zero_limits = {
        "limits": {"max_issues": 0, "max_bytes": 0},
        "issues": [{"id": "iss_a", "identifier": "AM-1", "status": "backlog"}],
    }
    yield (
        "apply-limits-zero-falls-back",
        {"op": "apply_issue_limits", "snapshot": zero_limits},
        mod.apply_issue_limits(zero_limits),
    )
    yield (
        "apply-limits-empty-limits-block",
        {"op": "apply_issue_limits", "snapshot": {"limits": {}, "issues": []}},
        mod.apply_issue_limits({"limits": {}, "issues": []}),
    )
    yield (
        "apply-limits-missing-limits",
        {"op": "apply_issue_limits", "snapshot": {"issues": [{"id": "iss_a", "status": "backlog"}]}},
        mod.apply_issue_limits({"issues": [{"id": "iss_a", "status": "backlog"}]}),
    )
    yield (
        "apply-limits-filters-non-objects",
        {
            "op": "apply_issue_limits",
            "snapshot": {
                "issues": [
                    {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
                    "not-an-issue",
                    {"id": "iss_a", "identifier": "AM-1", "status": "backlog"},
                ],
                "managed_projects": [None, {"project_key": "beta"}, {"project_key": "alpha"}],
            },
        },
        mod.apply_issue_limits(
            {
                "issues": [
                    {"id": "iss_b", "identifier": "AM-2", "status": "todo"},
                    "not-an-issue",
                    {"id": "iss_a", "identifier": "AM-1", "status": "backlog"},
                ],
                "managed_projects": [None, {"project_key": "beta"}, {"project_key": "alpha"}],
            }
        ),
    )
    yield (
        "apply-limits-issue-cap-out-of-bounds",
        {"op": "apply_issue_limits", "snapshot": {"limits": {"max_issues": 5001}, "issues": []}},
        snapshot_error(
            lambda: mod.apply_issue_limits({"limits": {"max_issues": 5001}, "issues": []})
        ),
    )
    yield (
        "apply-limits-byte-cap-out-of-bounds",
        {"op": "apply_issue_limits", "snapshot": {"limits": {"max_bytes": 1023}, "issues": []}},
        snapshot_error(
            lambda: mod.apply_issue_limits({"limits": {"max_bytes": 1023}, "issues": []})
        ),
    )

    # validate_snapshot: every message text and both flags.
    yield (
        "validate-root-not-object",
        {"op": "validate_snapshot", "snapshot": []},
        snapshot_error(lambda: mod.validate_snapshot([])),
    )
    wrong_version = dict(skeleton)
    wrong_version["snapshot_schema_version"] = "nope"
    yield (
        "validate-wrong-schema-version",
        {"op": "validate_snapshot", "snapshot": wrong_version},
        snapshot_error(lambda: mod.validate_snapshot(wrong_version)),
    )
    missing_version = dict(skeleton)
    del missing_version["snapshot_schema_version"]
    yield (
        "validate-missing-schema-version",
        {"op": "validate_snapshot", "snapshot": missing_version},
        snapshot_error(lambda: mod.validate_snapshot(missing_version)),
    )
    wrong_controller = dict(skeleton)
    wrong_controller["controller"] = "other_controller"
    yield (
        "validate-wrong-controller",
        {"op": "validate_snapshot", "snapshot": wrong_controller},
        snapshot_error(lambda: mod.validate_snapshot(wrong_controller)),
    )
    missing_field = dict(skeleton)
    del missing_field["scan_metrics"]
    yield (
        "validate-missing-required-field",
        {"op": "validate_snapshot", "snapshot": missing_field},
        snapshot_error(lambda: mod.validate_snapshot(missing_field)),
    )
    blank_now = dict(skeleton)
    blank_now["now_jst"] = " \t "
    yield (
        "validate-empty-now-jst",
        {"op": "validate_snapshot", "snapshot": blank_now},
        snapshot_error(lambda: mod.validate_snapshot(blank_now)),
    )
    issues_not_array = dict(skeleton)
    issues_not_array["issues"] = {}
    yield (
        "validate-issues-not-array",
        {"op": "validate_snapshot", "snapshot": issues_not_array},
        snapshot_error(lambda: mod.validate_snapshot(issues_not_array)),
    )
    limits_not_object = dict(skeleton)
    limits_not_object["limits"] = []
    yield (
        "validate-limits-not-object",
        {"op": "validate_snapshot", "snapshot": limits_not_object},
        snapshot_error(lambda: mod.validate_snapshot(limits_not_object)),
    )
    error_present = dict(skeleton)
    error_present["error"] = {"code": "capture_failed", "message": "multica timed out"}
    yield (
        "validate-error-without-allow",
        {"op": "validate_snapshot", "snapshot": error_present},
        snapshot_error(lambda: mod.validate_snapshot(error_present)),
    )
    yield (
        "validate-error-with-allow",
        {"op": "validate_snapshot", "snapshot": error_present, "allow_error": True},
        mod.validate_snapshot(error_present, allow_error=True),
    )
    error_malformed = dict(skeleton)
    error_malformed["error"] = {"code": "capture_failed"}
    yield (
        "validate-error-malformed-with-allow",
        {"op": "validate_snapshot", "snapshot": error_malformed, "allow_error": True},
        snapshot_error(lambda: mod.validate_snapshot(error_malformed, allow_error=True)),
    )
    truncated = dict(skeleton)
    truncated["limits"] = {
        "max_issues": 2,
        "max_bytes": 2000000,
        "issues_truncated": True,
        "bytes_truncated": False,
        "truncation_reason": "max_issues",
    }
    yield (
        "validate-truncated-without-allow",
        {"op": "validate_snapshot", "snapshot": truncated},
        snapshot_error(lambda: mod.validate_snapshot(truncated)),
    )
    yield (
        "validate-truncated-with-allow",
        {"op": "validate_snapshot", "snapshot": truncated, "allow_truncated": True},
        mod.validate_snapshot(truncated, allow_truncated=True),
    )
    bytes_truncated = dict(skeleton)
    bytes_truncated["limits"] = {
        "max_issues": 200,
        "max_bytes": 1024,
        "issues_truncated": False,
        "bytes_truncated": True,
        "truncation_reason": None,
    }
    yield (
        "validate-bytes-truncated-reason-none",
        {"op": "validate_snapshot", "snapshot": bytes_truncated},
        snapshot_error(lambda: mod.validate_snapshot(bytes_truncated)),
    )
    entry_not_object = dict(skeleton)
    entry_not_object["issues"] = ["not-an-issue"]
    yield (
        "validate-issue-entry-not-object",
        {"op": "validate_snapshot", "snapshot": entry_not_object},
        snapshot_error(lambda: mod.validate_snapshot(entry_not_object)),
    )
    missing_id = dict(skeleton)
    missing_id["issues"] = [{"status": "backlog", "identifier": "AM-1"}]
    yield (
        "validate-issue-missing-id",
        {"op": "validate_snapshot", "snapshot": missing_id},
        snapshot_error(lambda: mod.validate_snapshot(missing_id)),
    )
    missing_status = dict(skeleton)
    missing_status["issues"] = [{"id": "iss_a", "identifier": "AM-1"}]
    yield (
        "validate-issue-missing-status",
        {"op": "validate_snapshot", "snapshot": missing_status},
        snapshot_error(lambda: mod.validate_snapshot(missing_status)),
    )

    # load_snapshot_file / write_canonical_snapshot: normalized value plus hash meta.
    pretty = json.dumps(reverse_keys(base), indent=2, ensure_ascii=False)
    yield (
        "load-snapshot-file",
        {"op": "load_snapshot_file", "data": pretty, "snapshot_path": "snapshot.json"},
        load_case(mod, pretty),
    )
    yield (
        "load-snapshot-file-root-not-object",
        {"op": "load_snapshot_file", "data": "[]", "snapshot_path": "snapshot.json"},
        load_case(mod, "[]"),
    )
    limited = base_snapshot(mod)
    limited["limits"] = {"max_issues": 1, "max_bytes": 2000000}
    limited_text = json.dumps(limited)
    yield (
        "load-snapshot-file-truncates",
        {
            "op": "load_snapshot_file",
            "data": limited_text,
            "snapshot_path": "truncated.json",
            "allow_truncated": True,
        },
        load_case(mod, limited_text, snapshot_path="truncated.json", allow_truncated=True),
    )
    yield (
        "write-canonical-snapshot",
        {
            "op": "write_canonical_snapshot",
            "snapshot": reverse_keys(base),
            "snapshot_path": "out.snapshot.json",
        },
        write_case(mod, reverse_keys(base), snapshot_path="out.snapshot.json"),
    )

    # Selector predicates.
    yield (
        "issue-has-running-run-flag-true",
        {"op": "issue_has_running_run", "snapshot": base, "issue_key": "AM-202"},
        mod.issue_has_running_run(base, "AM-202"),
    )
    yield (
        "issue-has-running-run-flag-false",
        {"op": "issue_has_running_run", "snapshot": base, "issue_key": "AM-201"},
        mod.issue_has_running_run(base, "AM-201"),
    )
    yield (
        "issue-has-running-run-flag-wins-over-counts",
        {"op": "issue_has_running_run", "snapshot": base, "issue_key": "AM-200"},
        mod.issue_has_running_run(base, "AM-200"),
    )
    yield (
        "issue-has-running-run-missing-key",
        {"op": "issue_has_running_run", "snapshot": base, "issue_key": "AM-999"},
        mod.issue_has_running_run(base, "AM-999"),
    )
    yield (
        "evidence-for-issue",
        {"op": "evidence_for_issue", "snapshot": base, "issue_id": "iss_snap_2"},
        mod.evidence_for_issue(base, "iss_snap_2"),
    )
    yield (
        "evidence-for-issue-missing",
        {"op": "evidence_for_issue", "snapshot": base, "issue_id": "iss_snap_9"},
        mod.evidence_for_issue(base, "iss_snap_9"),
    )
    non_object_evidence = dict(base)
    non_object_evidence["evidence_preflight_by_issue_id"] = {"iss_snap_1": "not-an-object"}
    yield (
        "evidence-for-issue-non-object",
        {"op": "evidence_for_issue", "snapshot": non_object_evidence, "issue_id": "iss_snap_1"},
        mod.evidence_for_issue(non_object_evidence, "iss_snap_1"),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to backlog_promoter_snapshot_common.py")
    args = parser.parse_args()
    mod = load_module(Path(args.module).resolve())

    names = []
    for name, request, expected in cases(mod):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        for suffix, document in (("input", request), ("expected", expected)):
            path = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            path.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
