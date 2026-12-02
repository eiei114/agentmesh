"""Regenerate the expected JSON from the vault's requeue module.

Each `*.input.json` is one stdio request. The script imports the actual
`requeue-provider-quota-holds.py` from the vault checkout (its own imports stay
on `sys.path`) and calls only the ported functions: `stamp`, `latest_failure`,
`requeue_reason`, `metadata_steps` and `metadata_command`.

The runs and tasks carry the caller's lane-health classification as
`infra_failure`. Python classifies from the `error` string with
`lane_health.INFRA`, so the script asserts every supplied flag equals what that
pattern answers. A fixture whose flag disagreed with the oracle would prove
nothing, and the two implementations would answer differently.

Nothing else is read: no issue, journal, policy or controller state.
"""

import importlib.util
import json
import sys
from datetime import datetime
from pathlib import Path

WINDOW_ERRORS = ("active_run", "terminal_run_unknown", "latest_run_not_infra_failure")


def failure(reason):
    return {"error": {"kind": "failed", "message": reason}}


def assert_classified(oracle, rows):
    for row in rows or []:
        expected = bool(oracle.lane_health.INFRA.search(str(row.get("error") or "")))
        assert row.get("infra_failure", False) is expected, (row, expected)
        assert isinstance(row.get("infra_failure", False), bool), row


def stamp(oracle, request):
    value = oracle.stamp(request["run"])
    return None if value is None else value.isoformat()


def latest_failure(oracle, request):
    assert_classified(oracle, request.get("runs"))
    try:
        return oracle.latest_failure(
            request.get("runs") or [], allow_active=request.get("allow_active", False)
        )
    except ValueError as exc:
        assert str(exc) in WINDOW_ERRORS, exc
        return failure(str(exc))


def requeue_reason(oracle, request):
    assert_classified(oracle, request.get("tasks"))
    now = datetime.fromisoformat(request["now"].replace("Z", "+00:00"))
    return oracle.requeue_reason(
        request["issue"], request["failed"], request.get("tasks") or [], now
    )


def metadata_steps(oracle, request):
    try:
        return oracle.metadata_steps(request["issue"], request["failed"])
    except ValueError as exc:
        assert str(exc) == "metadata_capacity", exc
        return failure(str(exc))


def metadata_command(oracle, request):
    return oracle.metadata_command(request["ref"], request["step"])


OPERATIONS = {
    "stamp": stamp,
    "latest_failure": latest_failure,
    "requeue_reason": requeue_reason,
    "metadata_steps": metadata_steps,
    "metadata_command": metadata_command,
}


def load(source):
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location("requeue_provider_quota_holds", source)
    oracle = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(oracle)
    return oracle


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    oracle = load(source)
    for case in sorted(Path(__file__).parent.glob("*.input.json")):
        request = json.loads(case.read_text(encoding="utf-8"))
        expected = OPERATIONS[request["operation"]](oracle, request)
        out = case.with_name(case.name.replace(".input.json", ".expected.json"))
        out.write_text(
            json.dumps(expected, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main()
