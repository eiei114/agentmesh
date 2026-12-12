#!/usr/bin/env python3
"""Generate synthetic parity fixtures from the authoritative Python script.

Every expected file is produced by actually calling the Python functions
(`parse_stamp`, `in_flight`, `assess`, `findings`) in `direct-tick-status.py`.
No ledger, scheduler, clock or network is read: all inputs are synthetic.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys
from datetime import datetime
from pathlib import Path
from typing import Any

WORK_QUEUE = {"key": "work-queue", "task": "Synthetic-Work-Queue", "interval": 10, "limit": 30,
              "hours": list(range(1, 24))}
PROMOTER = {"key": "backlog-promoter", "task": "Synthetic-Promoter", "interval": 60, "limit": 60,
            "hours": list(range(1, 24))}
SENTINEL = {"key": "review-sentinel", "task": "Synthetic-Sentinel", "interval": 60, "limit": 60,
            "hours": list(range(1, 7)) + list(range(8, 24))}
DAYTIME = {"key": "daytime", "task": "Synthetic-Daytime", "interval": 10, "limit": 30,
           "hours": list(range(9, 18))}


def row(finished_at: str, ok: bool = True, **extra: Any) -> dict[str, Any]:
    return {"ok": ok, "finished_at": finished_at, **extra}


def running(last_run: str) -> dict[str, Any]:
    return {"state": "Running", "last_run": last_run, "last_result": 267009, "next_run": "2026-12-12T11:00:00+09:00"}


READY = {"state": "Ready", "last_run": "2026-12-12T10:00:00+09:00", "last_result": 0,
         "next_run": "2026-12-12T11:00:00+09:00"}

LONG_REASON = "synthetic failure detail " * 12

ASSESS: dict[str, dict[str, Any]] = {
    "assess-missing-task": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")], "task": None,
                            "now": "2026-12-12T10:05:00+09:00"},
    "assess-stale-inside-hours": {"spec": DAYTIME, "rows": [row("2026-12-12T11:00:00+09:00")], "task": READY,
                                  "now": "2026-12-12T12:00:00+09:00"},
    "assess-silent-outside-hours": {"spec": DAYTIME, "rows": [row("2026-12-12T11:00:00+09:00")], "task": READY,
                                    "now": "2026-12-12T20:00:00+09:00"},
    "assess-quiet-gap-not-stale": {"spec": PROMOTER, "rows": [row("2026-12-11T23:26:00+09:00")], "task": READY,
                                   "now": "2026-12-12T01:30:00+09:00"},
    "assess-no-rows-inside-hours": {"spec": WORK_QUEUE, "rows": [], "task": READY,
                                    "now": "2026-12-12T12:00:00+09:00"},
    "assess-in-flight-within-limit": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
                                      "task": running("2026-12-12T10:20:00+09:00"),
                                      "now": "2026-12-12T10:40:00+09:00"},
    "assess-in-flight-timeout": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
                                 "task": running("2026-12-12T10:05:00+09:00"),
                                 "now": "2026-12-12T10:45:00+09:00"},
    "assess-three-failures-beat-in-flight": {
        "spec": WORK_QUEUE,
        "rows": [row("2026-12-12T09:30:00+09:00"),
                 row("2026-12-12T09:40:00+09:00", False, reason="first synthetic failure"),
                 row("2026-12-12T09:50:00+09:00", False, health="timeout"),
                 row("2026-12-12T10:00:00+09:00", False, reason=LONG_REASON)],
        "task": running("2026-12-12T10:05:00+09:00"), "now": "2026-12-12T10:15:00+09:00"},
    "assess-degraded-one-failure": {
        "spec": WORK_QUEUE,
        "rows": [row("2026-12-12T09:50:00+09:00"), row("2026-12-12T10:00:00+09:00", False)],
        "task": READY, "now": "2026-12-12T10:05:00+09:00"},
    "assess-scheduler-seven-digit-offset": {
        "spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
        "task": running("2026-12-12T01:10:30.1234567+00:00"), "now": "2026-12-12T10:20:00+09:00"},
    "assess-scheduler-seven-digit-no-offset": {
        "spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
        "task": running("2026-12-12T10:10:00.9999999"), "now": "2026-12-12T10:20:00+09:00"},
    "assess-scheduler-not-newer-than-ledger": {
        "spec": WORK_QUEUE, "rows": [row("2026-12-12T10:10:00+09:00")],
        "task": running("2026-12-12T10:10:00+09:00"), "now": "2026-12-12T10:15:00+09:00"},
    "assess-minutes-round-half-even": {
        "spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
        "task": running("2026-12-12T10:05:00+09:00"), "now": "2026-12-12T10:05:15+09:00"},
    "assess-health-and-ok-variants": {
        "spec": WORK_QUEUE,
        "rows": [row("2026-12-12T09:00:00+09:00", True, health="ok"),
                 {"finished_at": "2026-12-12T09:10:00+09:00"},
                 row("2026-12-12T09:20:00+09:00", False, health=""),
                 {"ok": "true", "finished_at": "2026-12-12T09:30:00+09:00", "health": None},
                 row("2026-12-12T09:40:00+09:00", True)],
        "task": {"state": None, "last_run": None}, "now": "2026-12-12T09:45:00+09:00"},
    "assess-held-sources": {
        "spec": WORK_QUEUE,
        "rows": [row("2026-12-12T10:00:00+09:00", repair_recovery={"held": ["SYN-1", "SYN-2"]})],
        "task": READY, "now": "2026-12-12T10:05:00+09:00"},
    "assess-review-wakeups": {
        "spec": SENTINEL,
        "rows": [row("2026-12-12T09:00:00+09:00", health="review_triggered"),
                 row("2026-12-12T10:00:00+09:00", health="idle"),
                 row("2026-12-12T11:00:00+09:00", health="review_triggered")],
        "task": READY, "now": "2026-12-12T11:10:00+09:00"},
}

IN_FLIGHT: dict[str, dict[str, Any]] = {
    "in-flight-over-limit": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
                             "task": running("2026-12-12T10:05:00+09:00"), "now": "2026-12-12T10:45:00+09:00"},
    "in-flight-no-rows": {"spec": WORK_QUEUE, "rows": [], "task": running("2026-12-12T10:05:00"),
                          "now": "2026-12-12T10:10:00+09:00"},
    "in-flight-not-running": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")], "task": READY,
                              "now": "2026-12-12T10:10:00+09:00"},
    "in-flight-unparseable-last-run": {"spec": WORK_QUEUE, "rows": [row("2026-12-12T10:00:00+09:00")],
                                       "task": running("not a time"), "now": "2026-12-12T10:10:00+09:00"},
}

PARSE_STAMP: dict[str, Any] = {
    "parse-stamp-seven-digit-offset": "2026-12-12T10:00:00.1234567+09:00",
    "parse-stamp-zulu": "2026-12-12T01:00:00Z",
    "parse-stamp-naive-is-jst": "2026-12-12T10:00:00",
    "parse-stamp-garbage": "not a timestamp",
    "parse-stamp-null": None,
}


def load_python_implementation(path: Path) -> Any:
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location("direct_tick_status", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot import Python implementation: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def py_spec(spec: dict[str, Any]) -> dict[str, Any]:
    return {**spec, "hours": set(spec["hours"])}


def now_of(request: dict[str, Any]) -> datetime:
    return datetime.fromisoformat(request["now"])


def write_json(path: Path, value: Any) -> None:
    text = json.dumps(value, ensure_ascii=False, indent=2) + "\n"
    with path.open("w", encoding="utf-8", newline="\n") as fixture:
        fixture.write(text)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--implementation", type=Path, required=True)
    args = parser.parse_args()
    py = load_python_implementation(args.implementation)
    directory = Path(__file__).parent
    cases: list[tuple[str, dict[str, Any], Any]] = []
    summaries = []
    healthy = None
    for name, request in ASSESS.items():
        result = py.assess(py_spec(request["spec"]), request["rows"], request["task"], now_of(request))
        cases.append((name, request, result))
        summaries.append(result)
        if name == "assess-quiet-gap-not-stale":
            healthy = result
    for name, request in IN_FLIGHT.items():
        request = {"operation": "in_flight", **request}
        result = py.in_flight(py_spec(request["spec"]), request["rows"], request["task"], now_of(request))
        cases.append((name, request, result))
    for name, value in PARSE_STAMP.items():
        parsed = py.parse_stamp(value)
        cases.append((name, {"operation": "parse_stamp", "value": value}, parsed.isoformat() if parsed else None))
    summary = {"controllers": summaries}
    cases.append(("findings-from-assessments", {"operation": "findings", "summary": summary},
                  py.findings(summary)))
    quiet = {"controllers": [healthy]}
    cases.append(("findings-none-needed", {"operation": "findings", "summary": quiet}, py.findings(quiet)))
    for name, request, result in cases:
        write_json(directory / f"{name}.input.json", request)
        write_json(directory / f"{name}.expected.json", result)
    print(f"generated {len(cases)} Python parity fixtures")


if __name__ == "__main__":
    main()
