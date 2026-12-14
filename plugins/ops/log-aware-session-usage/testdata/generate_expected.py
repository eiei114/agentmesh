#!/usr/bin/env python3
"""Regenerate parity results from log_aware_token_efficiency_common.py."""
from __future__ import annotations

import datetime as dt
import json
import re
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
    """The session-file facts a request carries instead of a real file."""

    def __init__(
        self,
        name: str,
        *,
        exists: bool = True,
        size: int = 0,
        text: str = "",
        mtime: float = 0.0,
        stat_error: str | None = None,
        read_error: str | None = None,
    ) -> None:
        self._name = name
        self._exists = exists
        self._size = size
        self._text = text
        self._mtime = mtime
        self._stat_error = stat_error
        self._read_error = read_error

    @property
    def stem(self) -> str:
        return Path(self._name).stem

    def __str__(self) -> str:
        return self._name

    def exists(self) -> bool:
        return self._exists

    def stat(self) -> SimpleNamespace:
        if not self._exists:
            raise OSError("no such file")
        if self._stat_error is not None:
            raise OSError(self._stat_error)
        return SimpleNamespace(st_size=self._size, st_mtime=self._mtime)

    def read_text(self, encoding: str = "utf-8") -> str:
        if not self._exists or self._stat_error is not None:
            raise OSError("no such file")
        if self._read_error is not None:
            raise RuntimeError(self._read_error)
        return self._text


def timestamp(text: str | None) -> dt.datetime | None:
    return None if text is None else dt.datetime.fromisoformat(text)


def session_text(request: dict) -> str:
    if "lines" not in request:
        return request.get("text", "")
    text = "\n".join(request["lines"])
    if text.splitlines() != request["lines"]:
        raise FixtureError("`lines` must equal text.splitlines() of the joined text")
    return text


def extract_session_usage(request: dict) -> dict:
    text = session_text(request)
    size = request.get("size_bytes", 0)
    stat_error = request.get("stat_error")
    read_error = request.get("read_error")
    if stat_error is None and read_error is None:
        if len(text.encode("utf-8")) != size:
            raise FixtureError(
                f"size_bytes {size} is not the utf-8 length {len(text.encode('utf-8'))}"
            )
    path = SessionPath(
        request["session_file"],
        exists=request.get("exists", True),
        size=size,
        text=text,
        stat_error=stat_error,
        read_error=read_error,
    )
    return common.extract_session_usage(path)


def run(request: dict) -> object:
    op = request["op"]
    if op == "issue_workdir_pattern":
        return {
            "pattern": common.ISSUE_WORKDIR_PATTERN.pattern,
            "ignore_case": bool(common.ISSUE_WORKDIR_PATTERN.flags & re.IGNORECASE),
        }
    if op == "tool_loop_patterns":
        return [pattern.pattern for pattern in common.TOOL_LOOP_PATTERNS]
    if op == "session_id_from_path":
        return common.session_id_from_path(SessionPath(request["path"]))
    if op == "parse_session_timestamp":
        parsed = common.parse_session_timestamp(SessionPath(request["path"]))
        return None if parsed is None else parsed.isoformat()
    if op == "issue_key_from_workdir":
        return common.issue_key_from_workdir(request.get("value"))
    if op == "session_in_window":
        mtime = request.get("mtime")
        path = SessionPath(request["path"], exists=mtime is not None, mtime=mtime or 0.0)
        return common._session_in_window(
            path, timestamp(request.get("since")), timestamp(request.get("until"))
        )
    if op == "known_cost_usd":
        return common.known_cost_usd(request["row"])
    if op == "summarize_costs":
        return common.summarize_costs(request["rows"])
    if op == "format_cost_usd":
        return common.format_cost_usd(request.get("value"))
    if op == "extract_session_usage":
        return extract_session_usage(request)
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
