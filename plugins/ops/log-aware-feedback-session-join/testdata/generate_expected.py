#!/usr/bin/env python3
"""Regenerate parity results from log_aware_token_efficiency_common.py."""
from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import log_aware_token_efficiency_common as common


TESTDATA = Path(__file__).resolve().parent

# Python raises AttributeError, TypeError or ValueError on a malformed record
# shape. The Rust port reports every such case with this exact message.
MALFORMED = {"error": {"kind": "invalid_request", "message": "malformed input value"}}


class FixtureError(Exception):
    """A fixture that does not show the behaviour it is named for."""


def run(request: dict) -> Any:
    op = request["op"]
    if op == "join_sessions_with_feedback":
        kwargs: dict[str, Any] = {}
        if "top_n" in request:
            kwargs["top_n"] = request["top_n"]
        return common.join_sessions_with_feedback(
            request["session_records"], request["events"], **kwargs
        )
    if op == "event_join_keys":
        return common._event_join_keys(request["event"])
    if op == "event_session_paths":
        return common._event_session_paths(request["event"])
    if op == "unique_strings":
        return common._unique_strings(request["values"])
    if op == "compact_joined_record":
        return common._compact_joined_record(
            request["event"],
            request.get("session"),
            join_method=request["join_method"],
        )
    raise FixtureError(f"unknown op: {op}")


def methods(result: dict) -> list[str]:
    return [record["join_method"] for record in result["joined_records"]]


def verify(name: str, result: dict) -> None:
    """Check that a fixture shows the behaviour its name claims."""
    if name == "join-direct-session-and-orphans":
        assert result["joined_count"] == 1, name
        assert result["top_token_events"][0]["join_method"] == "session_file", name
        assert result["orphan_session_count"] == 1, name
    elif name == "join-missing-session-file-warns":
        assert methods(result) == ["issue_key_context"], name
        assert any("missing_session_file" in item for item in result["missing_session_warnings"]), name
    elif name == "join-fallback-context-without-session-file":
        assert methods(result) == ["issue_pr_context"], name
    elif name == "join-uses-issue-key-from-session-workdir":
        assert result["joined_session_count"] == 1, name
        assert result["orphan_session_count"] == 0, name
        assert methods(result) == ["issue_key_workdir"], name
    elif name == "join-two-events-share-one-issue-key":
        assert methods(result) == ["issue_key_workdir", "issue_key_context"], name
        assert result["join_method_counts"] == {
            "issue_key_workdir": 1,
            "issue_key_context": 1,
        }, name
        assert result["joined_session_count"] == 1, name
    elif name == "join-second-event-with-same-raw-issue-key-unmatched":
        # The context check asks whether this event is the first for that exact
        # key string, so a byte-identical repeat stays unmatched.
        assert methods(result) == ["issue_key_workdir"], name
        assert result["joined_count"] == 1, name
    elif name == "join-missing-session-file-then-workdir":
        assert result["missing_session_warnings"] == [
            "missing_session_file:sessions/stale/20260829t000000-ef56ab.jsonl"
        ], name
        assert methods(result) == ["issue_key_workdir"], name
    elif name == "join-duplicate-same-scope-key":
        # The context methods only ask whether this event is in the key's list,
        # so both members of the pair join through the same scope key.
        assert methods(result) == ["same_scope_context", "same_scope_context"], name
        assert result["joined_count"] == 2, name
    elif name == "join-compacts-away-zero-tokens-and-empty-warnings":
        record = result["joined_records"][0]
        assert "local_total_tokens" not in record, name
        assert "event_total_tokens" not in record, name
        assert "warnings" not in record, name
        assert record["controller"] == "session-inventory", name
    elif name == "join-top-n-truncation-uncapped-orphans":
        assert len(result["top_token_events"]) == 2, name
        assert len(result["orphan_sessions"]) == 2, name
        assert result["orphan_session_count"] == 3, name
    elif name == "join-missing-session-file-run-id-context":
        assert result["missing_session_warnings"] == [
            "missing_session_file:sessions/absent-run.jsonl"
        ], name
        assert methods(result) == ["run_id_context", "run_id_context"], name
    elif name == "join-normalized-path-match":
        assert result["matched_session_paths"] == [
            "sessions/20260802t010000-ab12cd.jsonl"
        ], name
    elif name == "join-malformed-session-record":
        raise FixtureError("an expected file is written for a valid result only")


def main() -> None:
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        name = input_path.name.removesuffix(".input.json")
        try:
            expected = run(request)
        except (ValueError, TypeError, AttributeError):
            expected = MALFORMED
        else:
            if isinstance(expected, dict):
                verify(name, expected)
        output_path = input_path.with_name(f"{name}.expected.json")
        with output_path.open("w", encoding="utf-8", newline="\n") as output_file:
            output_file.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
        print(output_path.name)


if __name__ == "__main__":
    main()
