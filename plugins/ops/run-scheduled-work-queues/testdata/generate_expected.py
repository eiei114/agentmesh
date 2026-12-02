"""Generate expected JSON pairs from the vault's tick oracle, never its runner."""

import importlib
import json
import sys
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

NOW = datetime(2026, 11, 5, 7, 0, tzinfo=timezone.utc)
OUT = Path(__file__).resolve().parent


def oracle(scripts):
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(scripts).resolve(strict=True)))
    return importlib.import_module("run-scheduled-work-queues")


def write(name, request, expected):
    for suffix, doc in [("input", request), ("expected", expected)]:
        (OUT / f"{name}.{suffix}.json").write_text(
            json.dumps(doc, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )


def error(message):
    return {"error": {"kind": "invalid_request", "message": message}}


def emit(module, name, state, now=NOW):
    """Run the module's own coalescing decision against a temp state file.

    A fake tick stands in for run_tick: it counts calls and returns a successful
    result, so the oracle takes exactly the branch a real tick would take. Only
    the temp state file is ever written; nothing is dispatched or scheduled.
    """
    request = {"previous_state": state, "now": now.isoformat()}
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "last.json"
        if state is not None:
            path.write_text(state, encoding="utf-8")
        calls = []

        def fake_tick(_root):
            calls.append(1)
            return {"ok": True, "health": "active", "todo_started": 0}

        result = module.coalesced_or_run(Path("."), path=path, tick=fake_tick, now=now)
    # The coalesced branch is the only one that reports this health and never
    # calls the fake tick.
    if result.get("health") == "coalesced":
        assert not calls, name
        expected = result
    else:
        assert len(calls) == 1, name
        expected = None
    write(name, request, expected)


def emit_error(module, name, state, now_text, message):
    """Record a rejected request after asserting how Python fails on it.

    The port owns the stable `invalid_request` key; the oracle decides whether
    the input is rejected at all. Python rejects a naive `now` when it compares
    it with the state's aware timestamp (TypeError), and rejects unparseable
    `now` text in `fromisoformat` (ValueError).
    """
    try:
        parsed = datetime.fromisoformat(now_text)
    except ValueError:
        parsed = None
    if parsed is not None and parsed.tzinfo is not None:
        raise AssertionError(name)
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "last.json"
        if state is not None:
            path.write_text(state, encoding="utf-8")
        if parsed is None:
            # Python rejects the text before touching the state, so there is no
            # function call to compare against; the port reports the stable key.
            try:
                datetime.fromisoformat(now_text)
            except ValueError:
                return write(
                    name, {"previous_state": state, "now": now_text}, error(message)
                )
            raise AssertionError(name)
        try:
            module.coalesced_or_run(
                Path("."), path=path, tick=lambda _root: {"ok": True}, now=parsed
            )
        except TypeError:
            pass
        else:
            raise AssertionError(name)
    write(name, {"previous_state": state, "now": now_text}, error(message))


def main():
    module = oracle(sys.argv[1])
    assert module.MIN_TICK_GAP == timedelta(minutes=4)
    minute_ago = NOW - timedelta(minutes=1)
    gap = timedelta(minutes=4)

    # Case names and inputs mirror test-work-queue-tick-coalesce.py, plus the
    # timestamp boundaries the acceptance criteria name.
    emit(module, "first-tick", None)
    emit(module, "recent-minute", json.dumps({"finished_at": minute_ago.isoformat()}))
    emit(module, "equal-timestamp", json.dumps({"finished_at": NOW.isoformat()}))
    emit(
        module,
        "just-below-gap",
        json.dumps({"finished_at": (NOW - gap + timedelta(microseconds=1)).isoformat()}),
    )
    emit(
        module,
        "exactly-four-minutes",
        json.dumps({"finished_at": (NOW - gap).isoformat()}),
    )
    emit(
        module,
        "normal-cadence",
        json.dumps({"finished_at": (NOW - timedelta(minutes=6)).isoformat()}),
    )
    emit(
        module,
        "future-timestamp",
        json.dumps({"finished_at": (NOW + timedelta(hours=1)).isoformat()}),
    )
    emit(
        module,
        "future-by-a-microsecond",
        json.dumps({"finished_at": (NOW + timedelta(microseconds=1)).isoformat()}),
    )
    emit(module, "naive-timestamp", json.dumps({"finished_at": "2026-11-05T06:59:00"}))
    emit(module, "missing-finished-at", json.dumps({"health": "active"}))
    emit(module, "not-json", "not json")
    emit(module, "invalid-timestamp-text", json.dumps({"finished_at": "yesterday"}))
    emit(module, "invalid-timestamp-type", json.dumps({"finished_at": 12}))
    emit(module, "state-is-a-list", json.dumps([1, 2]))
    emit(module, "state-is-a-string", json.dumps("last.json"))
    emit(module, "empty-object", "{}")
    emit(
        module,
        "utc-offset",
        json.dumps({"finished_at": (NOW + timedelta(hours=9) - timedelta(minutes=1)).isoformat()}),
    )
    emit(
        module,
        "offset-seconds",
        json.dumps({"finished_at": "2026-11-05T15:59:30+09:00:30"}),
    )
    emit(
        module,
        "offset-seconds-outside-gap",
        json.dumps({"finished_at": "2026-11-05T15:55:00+09:00:30"}),
    )
    emit(
        module,
        "utc-zulu",
        json.dumps({"finished_at": (NOW - timedelta(minutes=2)).isoformat().replace("+00:00", "Z")}),
    )
    emit(
        module,
        "space-separator",
        json.dumps({"finished_at": "2026-11-05 06:59:00+00:00"}),
    )
    emit(
        module,
        "exactly-four-minutes-other-offset",
        json.dumps({"finished_at": (NOW + timedelta(hours=9) - gap).isoformat()}),
    )
    emit(
        module,
        "now-in-other-offset",
        json.dumps({"finished_at": minute_ago.isoformat()}),
        now=NOW.astimezone(timezone(timedelta(hours=9))),
    )

    emit_error(
        module,
        "now-naive",
        json.dumps({"finished_at": minute_ago.isoformat()}),
        "2026-11-05T07:00:00",
        "scheduled_tick_now_must_be_aware",
    )
    emit_error(
        module,
        "now-invalid",
        json.dumps({"finished_at": minute_ago.isoformat()}),
        "not a timestamp",
        "scheduled_tick_now_unknown",
    )
    emit_error(
        module,
        "now-missing-minutes",
        json.dumps({"finished_at": minute_ago.isoformat()}),
        "2026-11-05T7:00",
        "scheduled_tick_now_unknown",
    )


if __name__ == "__main__":
    main()
