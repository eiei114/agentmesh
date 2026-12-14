#!/usr/bin/env python3
"""Regenerate parity results from log_aware_token_efficiency_common.py."""
from __future__ import annotations

import datetime as dt
import io
import json
from pathlib import Path
from types import SimpleNamespace

import log_aware_token_efficiency_common as common


TESTDATA = Path(__file__).resolve().parent

# Python raises on malformed input values. The Rust port reports every such
# case with this exact `invalid_request` message.
MALFORMED = {"error": {"kind": "invalid_request", "message": "malformed input value"}}

READ_WARNING_PREFIX = "daemon_log_read_failed:"


class FixtureError(Exception):
    """A fixture that does not describe a fact the Python code would see."""


class AbsentPath:
    """A log candidate the daemon directory does not hold."""

    def __init__(self, name: str) -> None:
        self._name = name

    def __truediv__(self, name: str) -> "AbsentPath":
        return AbsentPath(f"{self._name}/{name}")

    def __str__(self) -> str:
        return self._name

    def exists(self) -> bool:
        return False

    def is_file(self) -> bool:
        return False

    def glob(self, pattern: str) -> list[object]:
        return []


class FakeLogFile:
    """One log file's facts: its bytes, its mtime and an optional read error."""

    def __init__(
        self,
        name: str,
        *,
        data: bytes = b"",
        mtime: float = 0.0,
        read_error: str | None = None,
        exists: bool = True,
    ) -> None:
        self._name = name
        self._data = data
        self._mtime = mtime
        self._read_error = read_error
        self._exists = exists

    def __truediv__(self, name: str) -> AbsentPath:
        return AbsentPath(f"{self._name}/{name}")

    def __str__(self) -> str:
        return self._name

    def exists(self) -> bool:
        return self._exists

    def is_file(self) -> bool:
        return self._exists

    def stat(self) -> SimpleNamespace:
        return SimpleNamespace(st_size=len(self._data), st_mtime=self._mtime)

    def open(self, mode: str = "rb") -> io.BytesIO:
        if mode != "rb":
            raise OSError(f"unsupported mode {mode}")
        if self._read_error is not None:
            raise OSError(self._read_error)
        return io.BytesIO(self._data)

    def glob(self, pattern: str) -> list[object]:
        return []


class FakeMulticaDir:
    """The `~/.multica` shape `_daemon_log_paths` walks."""

    def __init__(self, log_file: FakeLogFile, read_failures: list[FakeLogFile]) -> None:
        self._log_file = log_file
        self._read_failures = read_failures

    def __truediv__(self, name: str) -> object:
        if name == "daemon.log":
            return self._log_file
        return AbsentPath(name)

    def glob(self, pattern: str) -> list[object]:
        return list(self._read_failures)


def request_lines(request: dict) -> list[str]:
    if "lines" in request:
        return list(request["lines"])
    return request.get("text", "").splitlines()


def read_failure_path(warning: str) -> FakeLogFile:
    """Rebuild the log file whose failed read produced a declared warning."""
    rest = warning.removeprefix(READ_WARNING_PREFIX)
    name, _, error = rest.partition(":")
    if not name or not error:
        raise FixtureError(f"unusable read-failure warning: {warning}")
    return FakeLogFile(name, mtime=1.0, read_error=error)


def analyze(request: dict) -> dict:
    lines = request_lines(request)
    text = "\n".join(lines)
    data = text.encode("utf-8")
    prefix = request.get("partial_prefix")
    declared_warnings = list(request.get("warnings", []))
    if any(not warning.startswith(READ_WARNING_PREFIX) for warning in declared_warnings):
        raise FixtureError("`warnings` may only carry daemon_log_read_failed entries")
    read_failures = [read_failure_path(warning) for warning in declared_warnings]
    if prefix is not None:
        payload = prefix.encode("utf-8") + b"\n" + data
        max_log_bytes = len(data) + 1
    else:
        payload = data
        max_log_bytes = max(len(data), 1)
    log_file = FakeLogFile("daemon.log", data=payload)
    runtimes = request.get("runtime_online")
    if runtimes is None:
        runtimes = [{"status": "online"} for _ in range(request.get("online_runtime_count", 0))]
    health = common.analyze_daemon_health(
        multica_dir=FakeMulticaDir(log_file, read_failures),
        since=bound(request, "since"),
        until=bound(request, "until"),
        max_log_bytes=max_log_bytes,
        daemon_status_fn=lambda: request.get("daemon_status", "unknown"),
        runtime_online_fn=lambda: runtimes,
    )
    if health["log_bytes_scanned"] != request["log_bytes_scanned"]:
        raise FixtureError(
            f"log_bytes_scanned {request['log_bytes_scanned']} is not the {health['log_bytes_scanned']} Python scanned"
        )
    if health["log_scan_truncated"] != request.get("log_scan_truncated", False):
        raise FixtureError(
            f"log_scan_truncated {request.get('log_scan_truncated', False)} is not {health['log_scan_truncated']}"
        )
    return health


def bound(request: dict, key: str) -> dt.datetime | None:
    text = request.get(key)
    return None if text is None else dt.datetime.fromisoformat(text)


def run(request: dict) -> object:
    op = request["op"]
    if op == "daemon_patterns":
        return {
            "heartbeat": [pattern.pattern for pattern in common.HEARTBEAT_PATTERNS],
            "reconnect": [pattern.pattern for pattern in common.RECONNECT_PATTERNS],
            "error": [pattern.pattern for pattern in common.ERROR_PATTERNS],
            "warning": [pattern.pattern for pattern in common.WARNING_PATTERNS],
        }
    if op == "classify_daemon_line":
        return common._classify_daemon_line(request["line"])
    if op == "daemon_line_timestamp":
        parsed = common._daemon_line_timestamp(request["line"])
        return None if parsed is None else parsed.isoformat()
    if op == "analyze_daemon_health":
        return analyze(request)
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
