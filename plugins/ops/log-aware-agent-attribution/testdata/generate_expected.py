#!/usr/bin/env python3
"""Regenerate parity results from log_aware_token_efficiency_common.py."""
from __future__ import annotations

import json
from pathlib import Path
from types import SimpleNamespace

import log_aware_token_efficiency_common as common


TESTDATA = Path(__file__).resolve().parent

# Python raises on malformed input values. The Rust port reports every such
# case with this exact `invalid_request` message.
MALFORMED = {"error": {"kind": "invalid_request", "message": "malformed input value"}}


class FixtureError(Exception):
    """A fixture that does not describe a fact the Python code would see."""


class SessionPath:
    """The session-file facts a session record was built from."""

    def __init__(self, name: str, text: str) -> None:
        self._name = name
        self._text = text

    @property
    def stem(self) -> str:
        return Path(self._name).stem

    def __str__(self) -> str:
        return self._name

    def exists(self) -> bool:
        return True

    def stat(self) -> SimpleNamespace:
        return SimpleNamespace(st_size=len(self._text.encode("utf-8")), st_mtime=0.0)

    def read_text(self, encoding: str = "utf-8") -> str:
        return self._text


def guard_session_records(request: dict) -> None:
    """Refuse a fixture whose session record is not what Python would build.

    `python_session_lines` maps a session file name to the synthetic JSONL text
    the vault wrapper would have parsed. The generator rebuilds the record with
    `extract_session_usage` and requires the checked-in `session_records` entry
    to be exactly that. The port itself never reads the guard field.
    """
    lines_by_file = request.get("python_session_lines")
    if lines_by_file is None:
        return
    records = {record["session_file"]: record for record in request["session_records"]}
    for session_file, text in lines_by_file.items():
        if session_file not in records:
            raise FixtureError(f"python_session_lines names unknown session {session_file}")
        expected = common.extract_session_usage(SessionPath(session_file, text))
        if records[session_file] != expected:
            raise FixtureError(
                f"{session_file}: session_records entry is not what extract_session_usage returns"
            )


def run(request: dict) -> object:
    op = request["op"]
    if op == "attribute_sessions_to_agent_tasks":
        guard_session_records(request)
        return common.attribute_sessions_to_agent_tasks(
            request["session_records"],
            request["task_records"],
            top_n=request.get("top_n", 10),
        )
    raise FixtureError(f"unknown op: {op}")


def main() -> None:
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        try:
            expected = run(request)
        except (ValueError, TypeError, AttributeError):
            expected = MALFORMED
        output_path = input_path.with_name(
            input_path.name.removesuffix(".input.json") + ".expected.json"
        )
        with output_path.open("w", encoding="utf-8", newline="\n") as output_file:
            output_file.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
        print(output_path.name)


if __name__ == "__main__":
    main()
