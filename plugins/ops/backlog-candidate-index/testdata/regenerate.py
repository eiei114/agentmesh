"""Generate synthetic parity fixtures by executing only the index helpers.

The generator imports nothing but `backlog_candidate_index.py` (by path, with
`importlib`, so no selector, apply script, controller or Multica call runs) and
writes one `.input.json`/`.expected.json` pair per case. Every expected file is
the module's own return value for the matching input, so a Rust decision that
differs from Python fails the suite.

The crate has no filesystem access, so the generator is where the Python module
still sees one: `save_candidate_index` writes into a temporary directory and the
generator reads the file back, which is how `payload` is "the document the
caller would write". `update_candidate_index_after_apply` is given the same
temporary file, and `payload` is the repaired document when the call changed
something and `null` when it did not. `load_candidate_index` is handed the
request's cache text as a file. `cache_exists` in the request is Python's
`path.exists()`: when it is false the generator never creates the file.

`index_contract` is the only case that is not a function call: it reports the
module's own `INDEX_STATUSES`, `ISSUE_FIELDS` and `DEFAULT_INDEX_TTL_MINUTES`.
`INDEX_STATUSES` is a `frozenset` there, so the generator sorts it for a stable
expected file.

Inputs are synthetic: `iss-am-nnn` ids, `AM-nnn` identifiers, RFC-3339
timestamps and `00000000-0000-4000-8000-0000000000nn` project ids. No real issue
id, captured Multica payload or vault path appears in a fixture.
"""

import argparse
import importlib.util
import json
import tempfile
from datetime import datetime
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent

NOW = "2026-08-13T00:00:00+00:00"
PROJECT_ID = "00000000-0000-4000-8000-000000000001"

MODULE = None


def load_module(path):
    spec = importlib.util.spec_from_file_location("backlog_candidate_index", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def now_of(text):
    return datetime.fromisoformat(text)


def compact_text(value):
    """The cache text a producer would have left on disk."""
    return json.dumps(value, ensure_ascii=False)


def issue(identifier, *, status="backlog", metadata=None, **extra):
    row = {
        "id": "iss-" + identifier.lower(),
        "identifier": identifier,
        "status": status,
        "title": "Synthetic " + identifier,
        "project_id": PROJECT_ID,
        "metadata": metadata if metadata is not None else {},
    }
    row.update(extra)
    return row


def cache(issues, *, schema_version=1, generated_at=NOW, state_counts=None):
    document = {"schema_version": schema_version, "generated_at": generated_at}
    if state_counts is not None:
        document["state_counts"] = state_counts
    document["issues"] = issues
    return document


def state_request(row):
    return {"op": "candidate_state", "issue": row}


def compact_request(row):
    return {"op": "compact_issue", "issue": row}


def refresh_request(statuses, early_stop_reason=None):
    request = {"op": "candidate_index_refresh_is_complete", "statuses_scanned": statuses}
    if early_stop_reason is not None:
        request["early_stop_reason"] = early_stop_reason
    return request


def load_request(document, *, cache_exists=True, now=NOW, ttl_minutes=120):
    return {
        "op": "load_candidate_index",
        "cache_exists": cache_exists,
        "payload": None if document is None else compact_text(document),
        "now": now,
        "ttl_minutes": ttl_minutes,
    }


def save_request(issues, *, now=NOW):
    return {"op": "save_candidate_index", "now": now, "issues": issues}


def update_request(
    document, *, cache_exists=True, promoted=(), age_boosted=()
):
    return {
        "op": "update_candidate_index_after_apply",
        "cache_exists": cache_exists,
        "payload": None if document is None else compact_text(document),
        "promoted_issue_ids": list(promoted),
        "age_boosted_issue_ids": list(age_boosted),
    }


def write_cache(path, request):
    if not request["cache_exists"]:
        return
    assert request["payload"] is not None, "a cache that exists needs its text"
    path.write_text(request["payload"], encoding="utf-8")


def run_load(request):
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "index.json"
        write_cache(path, request)
        rows, status, age_seconds, state_counts = MODULE.load_candidate_index(
            path, now=now_of(request["now"]), ttl_minutes=request["ttl_minutes"]
        )
    return {
        "rows": rows,
        "status": status,
        "age_seconds": age_seconds,
        "state_counts": state_counts,
    }


def run_save(request):
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "index.json"
        state_counts = MODULE.save_candidate_index(
            path, now=now_of(request["now"]), issues=request["issues"]
        )
        payload = json.loads(path.read_text(encoding="utf-8"))
    return {"payload": payload, "state_counts": state_counts}


def run_update(request):
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "index.json"
        write_cache(path, request)
        changed = MODULE.update_candidate_index_after_apply(
            path,
            promoted_issue_ids=set(request["promoted_issue_ids"]),
            age_boosted_issue_ids=set(request["age_boosted_issue_ids"]),
        )
        payload = json.loads(path.read_text(encoding="utf-8")) if changed else None
    return {
        "payload": payload,
        "state_counts": (payload or {}).get("state_counts") or {},
        "changed": changed,
    }


def run(request):
    op = request["op"]
    if op == "index_contract":
        return {
            "index_statuses": sorted(MODULE.INDEX_STATUSES),
            "issue_fields": list(MODULE.ISSUE_FIELDS),
            "default_index_ttl_minutes": MODULE.DEFAULT_INDEX_TTL_MINUTES,
        }
    if op == "candidate_state":
        return MODULE.candidate_state(request["issue"])
    if op == "compact_issue":
        return MODULE.compact_issue(request["issue"])
    if op == "candidate_index_refresh_is_complete":
        return MODULE.candidate_index_refresh_is_complete(
            early_stop_reason=request.get("early_stop_reason"),
            statuses_scanned=request["statuses_scanned"],
        )
    if op == "load_candidate_index":
        return run_load(request)
    if op == "save_candidate_index":
        return run_save(request)
    if op == "update_candidate_index_after_apply":
        return run_update(request)
    raise SystemExit("unknown op: " + op)


def case(name, request):
    return name, request


def cases():
    """Every request this crate answers, as (name, request) pairs."""
    yield case("index-contract", {"op": "index_contract"})

    # --- test_candidate_states_are_deterministic ----------------------------
    yield case(
        "state-age-boosted",
        state_request(issue("AM-001", metadata={"age_boosted": True})),
    )
    yield case(
        "state-split-required",
        state_request(issue("AM-002", metadata={"work_unit_split_required": True})),
    )
    yield case("state-blocked-status", state_request(issue("AM-003", status="blocked")))
    yield case("state-ready", state_request(issue("AM-004")))

    # --- the precedence the selector depends on ----------------------------
    yield case(
        "state-human-owned",
        state_request(issue("AM-005", metadata={"work_owner": "human"})),
    )
    yield case(
        "state-human-owned-beats-split-required",
        state_request(
            issue(
                "AM-006",
                metadata={
                    "work_owner": "human",
                    "work_unit_split_required": True,
                    "age_boosted": True,
                },
            )
        ),
    )
    yield case(
        "state-split-required-beats-blocked-metadata",
        state_request(
            issue(
                "AM-007",
                metadata={"work_unit_split_required": True, "blocked_reason": "synthetic"},
            )
        ),
    )
    yield case(
        "state-blocked-metadata-waiting-on",
        state_request(issue("AM-008", metadata={"waiting_on": "synthetic review"})),
    )
    yield case(
        "state-blocked-metadata-reason",
        state_request(issue("AM-009", metadata={"blocked_reason": "synthetic blocker"})),
    )
    yield case(
        "state-blocked-metadata-falsy-ignored",
        state_request(issue("AM-010", metadata={"waiting_on": "", "blocked_reason": None})),
    )
    yield case(
        "state-blocked-text-marker",
        state_request(issue("AM-011", description="Blocked: waiting on the merge")),
    )
    yield case(
        "state-blocked-text-marker-waiting-on",
        state_request(issue("AM-012", description="\n  Waiting on : review")),
    )
    yield case(
        "state-full-width-colon-blocked",
        state_request(issue("AM-013", description="blocked\uff1a pending decision")),
    )
    yield case(
        "state-text-marker-not-at-line-start",
        state_request(issue("AM-014", description="the issue is blocked: by scope")),
    )
    yield case(
        "state-age-boosted-and-blocked",
        # The acceptance case: the age boost raised it, then it was blocked.
        state_request(
            issue("AM-015", status="blocked", metadata={"age_boosted": True})
        ),
    )
    yield case(
        "state-age-boosted-with-text-marker",
        state_request(
            issue(
                "AM-016",
                metadata={"age_boosted": True},
                description="blocked: blocked wins over the boost",
            )
        ),
    )
    yield case(
        "state-metadata-not-an-object",
        # The acceptance case: `_metadata` falls back to {}.
        state_request(
            {
                "id": "iss-am-017",
                "identifier": "AM-017",
                "status": "backlog",
                "metadata": "not-an-object",
            }
        ),
    )
    yield case(
        "state-metadata-missing",
        state_request({"id": "iss-am-018", "identifier": "AM-018", "status": "backlog"}),
    )
    yield case(
        "state-truthy-non-boolean-flags",
        # Python tests `is True`, so 1 and "true" are not the flag.
        state_request(
            issue("AM-019", metadata={"age_boosted": 1, "work_unit_split_required": "true"})
        ),
    )

    # --- compact_issue -----------------------------------------------------
    yield case(
        "compact-drops-nulls-and-extra-fields",
        compact_request(
            issue(
                "AM-020",
                title=None,
                description=None,
                assignee_id=None,
                comments=["must not cache"],
                metadata={},
            )
        ),
    )
    yield case(
        "compact-keeps-falsy-values-and-field-order",
        compact_request(
            {
                "id": "iss-am-021",
                "identifier": "AM-021",
                "status": "backlog",
                "title": "",
                "description": "",
                "priority": 0,
                "project_id": PROJECT_ID,
                "assignee_id": "",
                "assignee_type": "agent",
                "created_at": "2026-08-01T00:00:00+00:00",
                "updated_at": "2026-08-02T00:00:00+00:00",
                "metadata": {"age_boosted": False},
                "extra": "dropped",
            }
        ),
    )

    # --- test_refresh_requires_complete_backlog_and_blocked_scan -----------
    yield case("refresh-complete", refresh_request(["blocked", "backlog"]))
    yield case(
        "refresh-early-stop",
        refresh_request(["blocked", "backlog"], early_stop_reason="max_issues_scanned"),
    )
    yield case("refresh-missing-status", refresh_request(["todo", "blocked"]))
    yield case(
        "refresh-empty-reason-is-complete",
        refresh_request(["backlog", "blocked"], early_stop_reason=""),
    )
    yield case("refresh-no-statuses", refresh_request([]))

    # --- test_cache_round_trip_stale_and_sanitized_fields ------------------
    round_trip_issues = [
        issue("AM-030", title="Ready"),
        issue("AM-031", status="todo", title="Active"),
    ]
    yield case("save-cache-round-trip", save_request(round_trip_issues))
    yield case("save-empty-issues", save_request([]))
    yield case(
        "save-keeps-only-index-statuses",
        save_request(
            [
                issue("AM-032", status="backlog"),
                issue("AM-033", status="blocked"),
                issue("AM-034", status="todo"),
                issue("AM-035", status="in_review"),
                issue("AM-036", status="done"),
            ]
        ),
    )
    yield case(
        "save-age-boosted-and-metadata-not-object",
        save_request(
            [
                issue("AM-037", metadata={"age_boosted": True}),
                {"id": "iss-am-038", "identifier": "AM-038", "status": "backlog", "metadata": 7},
            ]
        ),
    )
    yield case(
        "save-preserves-offset-in-generated-at",
        save_request([], now="2026-08-13T09:00:00.123456+09:00"),
    )
    yield case(
        "save-naive-now",
        save_request([], now="2026-08-13T00:00:00"),
    )

    round_trip_cache = cache(
        [
            {
                "id": "iss-am-030",
                "identifier": "AM-030",
                "status": "backlog",
                "candidate_index_state": "ready",
            }
        ],
        state_counts={"ready": 1},
    )
    yield case("load-cache-hit", load_request(round_trip_cache, now="2026-08-13T00:30:00+00:00"))
    yield case("load-cache-stale", load_request(round_trip_cache, now="2026-08-13T02:01:00+00:00"))
    yield case(
        "load-cache-hit-at-exact-ttl",
        load_request(round_trip_cache, now="2026-08-13T02:00:00+00:00"),
    )

    # --- load statuses and document gates ---------------------------------
    yield case("load-miss", load_request(None, cache_exists=False))
    yield case(
        "load-invalid-empty-file",
        {
            "op": "load_candidate_index",
            "cache_exists": True,
            "payload": "",
            "now": NOW,
            "ttl_minutes": 120,
        },
    )
    yield case(
        "load-invalid-json-text",
        {
            "op": "load_candidate_index",
            "cache_exists": True,
            "payload": "not json",
            "now": NOW,
            "ttl_minutes": 120,
        },
    )
    yield case(
        "load-invalid-schema-version",
        load_request(cache([], schema_version=2)),
    )
    yield case(
        "load-invalid-missing-schema-version",
        load_request({"generated_at": NOW, "issues": []}),
    )
    yield case(
        "load-invalid-generated-at",
        load_request(cache([], generated_at="not-a-date")),
    )
    yield case(
        "load-invalid-naive-generated-at",
        # A naive generated_at against an aware now is Python's TypeError.
        load_request(cache([], generated_at="2026-08-13T00:00:00")),
    )
    yield case(
        "load-invalid-issues-truthy-number",
        load_request({"schema_version": 1, "generated_at": NOW, "issues": 5}),
    )
    yield case(
        "load-future-generated-at",
        # The acceptance case: the age clamps to 0 and the cache is a hit.
        load_request(cache([], generated_at="2026-08-14T00:00:00+00:00")),
    )
    yield case(
        "load-schema-version-float",
        # Python: 1.0 == 1, so the gate passes.
        load_request({"schema_version": 1.0, "generated_at": NOW, "issues": []}),
    )
    yield case(
        "load-schema-version-true",
        # Python: True == 1, so the gate passes.
        load_request({"schema_version": True, "generated_at": NOW, "issues": []}),
    )
    yield case(
        "load-drops-non-object-rows",
        load_request(
            cache(
                [
                    {"id": "iss-am-040", "candidate_index_state": "ready"},
                    "not-a-row",
                    7,
                    None,
                    [],
                ],
                state_counts={"ready": 1},
            )
        ),
    )
    yield case(
        "load-state-counts-preserved",
        # The load never recomputes the counts it returns.
        load_request(
            cache(
                [
                    {"id": "iss-am-041", "candidate_index_state": "ready"},
                    {"id": "iss-am-042", "candidate_index_state": "blocked"},
                ],
                state_counts={"ready": 9, "blocked": 1, "unknown": 4},
            )
        ),
    )
    yield case(
        "load-state-counts-missing",
        load_request({"schema_version": 1, "generated_at": NOW, "issues": []}),
    )
    yield case(
        "load-state-counts-pairs",
        load_request(
            {
                "schema_version": 1,
                "generated_at": NOW,
                "state_counts": [["ready", 2], ["blocked", 1]],
                "issues": [],
            }
        ),
    )
    yield case(
        "load-stale-keeps-age-and-counts",
        load_request(
            cache([], generated_at="2026-08-13T00:00:00+00:00", state_counts={"ready": 2}),
            now="2026-08-13T03:00:00+00:00",
        ),
    )
    yield case(
        "load-zero-ttl",
        load_request(cache([], generated_at="2026-08-12T23:59:59+00:00"), now=NOW, ttl_minutes=0),
    )
    yield case(
        "load-negative-ttl-clamps",
        load_request(cache([], generated_at="2026-08-12T23:59:59+00:00"), now=NOW, ttl_minutes=-5),
    )

    # --- test_apply_update_removes_promoted_and_marks_age_boosted ----------
    apply_cache = cache(
        [
            {"id": "1", "identifier": "AM-050", "status": "backlog", "candidate_index_state": "ready"},
            {"id": "2", "identifier": "AM-051", "status": "backlog", "candidate_index_state": "ready"},
        ],
        state_counts={"ready": 2},
    )
    yield case(
        "update-removes-promoted-and-marks-age-boosted",
        update_request(apply_cache, promoted=["1"], age_boosted=["2"]),
    )
    yield case(
        "update-missing-cache",
        # The acceptance case: a flag-declared missing cache reports unchanged.
        update_request(apply_cache, cache_exists=False, promoted=["1"], age_boosted=["2"]),
    )
    yield case(
        "update-nothing-to-do",
        update_request(apply_cache, promoted=["9"], age_boosted=["8"]),
    )
    yield case(
        "update-promoted-wins-over-age-boosted",
        update_request(apply_cache, promoted=["1", "2"], age_boosted=["1", "2"]),
    )
    yield case(
        "update-unknown-bucket",
        update_request(
            cache(
                [
                    {"id": "1"},
                    {"id": "9", "candidate_index_state": ""},
                    {"id": "8", "candidate_index_state": 5},
                ]
            ),
            promoted=["1"],
        ),
    )
    yield case(
        "update-preserves-existing-metadata",
        update_request(
            cache(
                [
                    {
                        "id": "1",
                        "metadata": {"work_owner": "ai", "age_boosted": False},
                        "candidate_index_state": "ready",
                    }
                ]
            ),
            age_boosted=["1"],
        ),
    )
    yield case(
        "update-metadata-not-an-object",
        update_request(
            cache([{"id": "1", "metadata": "not-an-object", "candidate_index_state": "ready"}]),
            age_boosted=["1"],
        ),
    )
    yield case(
        "update-invalid-cache-text",
        {
            "op": "update_candidate_index_after_apply",
            "cache_exists": True,
            "payload": "not json",
            "promoted_issue_ids": ["1"],
            "age_boosted_issue_ids": [],
        },
    )
    yield case(
        "update-issues-truthy-number",
        update_request(
            {"schema_version": 1, "issues": 5},
            promoted=["1"],
        ),
    )
    yield case(
        "update-drops-non-object-rows",
        update_request(
            cache([{"id": "1", "candidate_index_state": "ready"}, "not-a-row", 7]),
            promoted=["1"],
        ),
    )
    yield case(
        "update-falsy-id-is-empty-string",
        update_request(
            cache([{"id": None, "candidate_index_state": "ready"}, {"id": 0, "candidate_index_state": "ready"}]),
            promoted=["", "0"],
        ),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to backlog_candidate_index.py")
    args = parser.parse_args()

    global MODULE
    MODULE = load_module(Path(args.module).resolve())

    names = []
    for name, request in cases():
        assert name not in names, "duplicate case " + name
        names.append(name)
        expected = run(request)
        for suffix, document in (("input", request), ("expected", expected)):
            path = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            path.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
