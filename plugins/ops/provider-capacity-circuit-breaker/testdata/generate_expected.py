"""Generate parity outputs from the owner vault's provider_capacity_circuit_breaker_common.py.

Each `<name>.input.json` is a stdio request with an `op` field naming a Python
function. This script calls that function directly and writes
`<name>.expected.json`; it never runs a Multica command and never touches the
vault's `mise` pin or any state file.

Request conventions (see the crate README):

- `now` is an ISO string, parsed with the module's own `_parse_dt` (a naive
  value is JST), so it is the same `datetime` a Python caller would pass.
- Functions that mutate `state` in place expect `state` in the request and
  return `{"state": <state after the call>, "result": <return value>}`.
- `apply_failure_observation` takes a plain `observation` object; the script
  wraps it in a `SimpleNamespace` with `failure_code`, `model_provider` and
  `model_name`, which is all the function reads from `FailureObservation`.
- `state_path` returns the path with `/` separators (`Path.as_posix()`).
- `fallback_for_agent` returns the Python tuple as a two-item array.

The Python tests that load a failed-run fixture for
`reconcile_provider_capacity_in_progress` are not ported; see
`testdata/README.md`.
"""

import argparse
import copy
import importlib.util
import json
import sys
from pathlib import Path
from types import SimpleNamespace

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SOURCE = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
    / "provider_capacity_circuit_breaker_common.py"
)


def load_module(path):
    scripts_dir = path.parent
    vault_root = scripts_dir.parents[2]
    # The module imports autopilot_common, morning_news_common and
    # schedule_collision_common from the vault.
    sys.path.insert(0, str(vault_root / "scripts"))
    sys.path.insert(0, str(scripts_dir))
    spec = importlib.util.spec_from_file_location(
        "provider_capacity_circuit_breaker_common", path
    )
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    op = request["op"]
    now = module._parse_dt(request["now"]) if "now" in request else None
    if op == "state_path":
        return module.state_path(Path(request["vault_root"])).as_posix()
    if op == "empty_state":
        return module.empty_state()
    if op == "lane_key":
        return module.lane_key(
            request.get("agent_name"),
            request.get("model_provider"),
            request.get("model_name"),
        )
    if op == "cooldown_minutes_for":
        return module.cooldown_minutes_for(request["failure_code"])
    if op == "fallback_for_agent":
        return list(
            module.fallback_for_agent(request.get("agent_name"), request.get("failure_code"))
        )
    if op == "circuit_status":
        return module.circuit_status(request.get("record"), now=now)
    state = copy.deepcopy(request["state"]) if "state" in request else None
    if op == "record_lane_failure":
        result = module.record_lane_failure(
            state,
            lane=request["lane"],
            failure_code=request["failure_code"],
            now=now,
            agent_name=request.get("agent_name"),
            model_provider=request.get("model_provider"),
            model_name=request.get("model_name"),
        )
        return {"state": state, "result": result}
    if op == "record_lane_success":
        result = module.record_lane_success(state, lane=request["lane"], now=now)
        return {"state": state, "result": result}
    if op == "evaluate_lane_admission":
        return module.evaluate_lane_admission(state, lane=request["lane"], now=now)
    if op == "evaluate_fallback_reroute":
        return module.evaluate_fallback_reroute(
            state,
            source_lane=request["source_lane"],
            source_agent=request.get("source_agent"),
            target_agent=request.get("target_agent"),
            target_lane=request.get("target_lane"),
            now=now,
            failure_code=request.get("failure_code"),
        )
    if op == "mark_fallback_used":
        result = module.mark_fallback_used(
            state,
            source_lane=request["source_lane"],
            target_lane=request["target_lane"],
            now=now,
            reroute_reason=request["reroute_reason"],
        )
        return {"state": state, "result": result}
    if op == "apply_failure_observation":
        observation = SimpleNamespace(
            failure_code=request["observation"]["failure_code"],
            model_provider=request["observation"].get("model_provider"),
            model_name=request["observation"].get("model_name"),
        )
        result = module.apply_failure_observation(
            state, observation, agent_name=request.get("agent_name"), now=now
        )
        return {"state": state, "result": result}
    if op == "apply_success_observation":
        result = module.apply_success_observation(
            state,
            agent_name=request.get("agent_name"),
            model_provider=request.get("model_provider"),
            model_name=request.get("model_name"),
            now=now,
        )
        return {"state": state, "result": result}
    if op == "suggest_route_with_circuit_breaker":
        return module.suggest_route_with_circuit_breaker(
            state,
            suggested_agent=request["suggested_agent"],
            model_provider=request.get("model_provider"),
            model_name=request.get("model_name"),
            now=now,
            failure_code=request.get("failure_code"),
        )
    if op == "observe_route_with_circuit_breaker":
        before = copy.deepcopy(state)
        result = module.observe_route_with_circuit_breaker(
            state,
            suggested_agent=request["suggested_agent"],
            model_provider=request.get("model_provider"),
            model_name=request.get("model_name"),
            now=now,
            failure_code=request.get("failure_code"),
        )
        if state != before:
            raise RuntimeError("observe_route_with_circuit_breaker mutated its input state")
        return result
    raise RuntimeError(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's provider_capacity_circuit_breaker_common.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = output_for(module, request)
        expected_path = input_path.with_name(
            input_path.name.removesuffix(".input.json") + ".expected.json"
        )
        expected_path.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected_path.name}")


if __name__ == "__main__":
    main()
