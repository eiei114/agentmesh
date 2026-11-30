"""Regenerate expected JSON by calling only the vault module's pure functions.

The request is a small operation envelope around `review_drain_common.evaluate`,
`review_drain_common._parse` and the `DEFAULTS` merge that `load_policy` performs.
No policy file, state file, clock, controller or execution gate is used.
"""

import importlib.util
import json
import sys
from datetime import datetime
from pathlib import Path


def evaluate(oracle, request):
    policy = request["policy"] if "policy" in request else dict(oracle.DEFAULTS)
    return oracle.evaluate(
        request.get("count"),
        policy,
        request.get("state") or {},
        datetime.fromisoformat(request["now"]),
    )


def resolve_policy(oracle, request):
    # load_policy's merge and band check, with the file read replaced by the
    # supplied payload.
    policy = dict(oracle.DEFAULTS)
    supplied = request.get("policy")
    if isinstance(supplied, dict):
        policy.update({key: supplied[key] for key in oracle.DEFAULTS if key in supplied})
    enter, exit_ = policy["enter_at"], policy["exit_at"]
    if not (isinstance(enter, int) and isinstance(exit_, int) and 0 <= exit_ < enter):
        policy["enabled"] = False
    return policy


def parse(oracle, request):
    parsed = oracle._parse(request.get("value"))
    return None if parsed is None else parsed.isoformat()


OPERATIONS = {
    "evaluate": evaluate,
    "resolve_policy": resolve_policy,
    "parse": parse,
}


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location("review_drain_common", source)
    oracle = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(oracle)
    for case in sorted(Path(__file__).parent.glob("*.input.json")):
        request = json.loads(case.read_text(encoding="utf-8"))
        expected = OPERATIONS[request["operation"]](oracle, request)
        out = case.with_name(case.name.replace(".input.json", ".expected.json"))
        out.write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
