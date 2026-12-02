"""Regenerate the expected JSON from the vault's `work-queue-fanout.py`.

Every `*.input.json` is one stdio request and every `*.expected.json` is what
the vault module answered for it. The script imports the actual module (its own
imports stay on `sys.path`) and calls only the ported helpers: `load_config`,
`dependency_ready`, `conflicts`, `available_lane`, `pick_candidates`, `job_key`,
`job_scope`, `job_authorized` and `local_guard_failure`.

Four inputs the module would read are supplied by the request instead, exactly
as the Rust port receives them, and the script patches only those seams:

- `load_config` gets the parsed policy written into a throwaway vault-shaped
  root, so the module's own JSON decode and validation run unchanged;
- `dependency_ready` gets the caller's `fetch` built from the request's
  `dependencies` map;
- `available_lane` gets `free_implementation_lanes.active_lanes` /
  `is_free_lane` patched to the request's lane sets, with an assertion that the
  sets agree with what those functions would answer;
- nothing else is read: no issue, journal, state file, network or Multica CLI.
"""

import importlib.util
import json
import sys
import tempfile
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent
DEPENDENCY_UNREADABLE = "dependency_status_unavailable"


def failure(reason):
    return {"error": {"kind": "failed", "message": reason}}


def load(source):
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location("work_queue_fanout", source)
    oracle = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(oracle)
    return oracle


def load_config(oracle, request):
    try:
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / oracle.POLICY
            path.parent.mkdir(parents=True)
            path.write_text(json.dumps(request["policy"]), encoding="utf-8")
            return oracle.load_config(Path(root))
    except ValueError as exc:
        assert str(exc) in {
            "invalid_parallel_queue_policy",
            "invalid_parallel_queue_role_limits",
        }, exc
        return failure(str(exc))


def dependency_ready(oracle, request):
    dependencies = request.get("dependencies") or {}

    def fetch(reference):
        return dependencies[reference]

    try:
        return oracle.dependency_ready(request["issue"], fetch)
    except KeyError:
        # Python propagates an unreadable lookup; the port answers a stable
        # failure so the caller cannot mistake it for a clear dependency.
        return failure(DEPENDENCY_UNREADABLE)


def conflicts(oracle, request):
    return oracle.conflicts(request["left"], request["right"])


def available_lane(oracle, request):
    implementation = request.get("implementation_lanes") or []
    free = request.get("free_lanes") or []
    primary = oracle.PRIMARY_IMPLEMENTATION_LANES
    for name in implementation:
        assert name in primary or name in free, (name, implementation, free)
    for name in free:
        assert name in implementation, (name, implementation, free)
    original_active = oracle.free_lanes.active_lanes
    original_free = oracle.free_lanes.is_free_lane
    free_set = frozenset(free)
    oracle.free_lanes.active_lanes = lambda *args, **kwargs: tuple(
        name for name in implementation if name not in primary
    )
    oracle.free_lanes.is_free_lane = lambda name, policy=None, _free=free_set: name in _free
    try:
        return oracle.available_lane(
            request["choices"], request.get("capacities") or {}, request.get("counts") or {}
        )
    finally:
        oracle.free_lanes.active_lanes = original_active
        oracle.free_lanes.is_free_lane = original_free


def pick_candidates(oracle, request):
    return oracle.pick_candidates(
        request["rows"],
        request.get("active") or [],
        request.get("slots", 5),
        request.get("role_limits"),
    )


def job_key(oracle, request):
    return oracle.job_key(request["row"])


def job_scope(oracle, request):
    return oracle.job_scope(request["issue"])


def job_authorized(oracle, request):
    return oracle.job_authorized(request["job"], request["record"])


def local_guard_failure(oracle, request):
    return oracle.local_guard_failure(request["reason"])


OPERATIONS = {
    "load_config": load_config,
    "dependency_ready": dependency_ready,
    "conflicts": conflicts,
    "available_lane": available_lane,
    "pick_candidates": pick_candidates,
    "job_key": job_key,
    "job_scope": job_scope,
    "job_authorized": job_authorized,
    "local_guard_failure": local_guard_failure,
}


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    oracle = load(source)
    for case in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(case.read_text(encoding="utf-8"))
        expected = OPERATIONS[request["op"]](oracle, request)
        out = case.with_name(case.name.replace(".input.json", ".expected.json"))
        out.write_text(
            json.dumps(expected, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main()
