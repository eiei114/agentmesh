"""Generate the lane-projection fixtures from the vault's Python module.

From the AgentMesh repository root, run:

```sh
python -B plugins/ops/free-implementation-lanes/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
```

The generator imports `free_implementation_lanes.py` and calls the original
`dispatch_inventory` and `active_lanes`. Every upstream value the Python code
would otherwise load comes from the fixture:

- `policy` is written to a synthetic `free-implementation-lanes.json` and read
  back through the real `load_policy`,
- `inventory` is written to a synthetic state directory and read back through
  the real `load_inventory`,
- `exhausted_models` replaces the `health.json` read: `active_exhausted` is
  patched to return the fixture's object.

`health.json` is never created, so the controller's own expiry sampling never
runs. A `null` field raises the exception Python would have raised for that
failed read, and a string field is written to the temporary file verbatim so a
truncated or non-JSON document is covered too. Nothing outside this directory
is read or written.
"""

import importlib.util
import json
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

NOW = datetime(2026, 11, 18, 1, tzinfo=timezone.utc)
POLICY_FILE = "free-implementation-lanes.json"
INVENTORY_FILE = "implementation-lanes.json"


def load_module(path):
    # The module imports `lane_health` and the sibling controller helpers from
    # its own directory; none of them runs a live call on import.
    sys.path.insert(0, str(path.parent.resolve(strict=True)))
    spec = importlib.util.spec_from_file_location("free_lane_oracle", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def fault(name):
    """The exception Python raises for that failed read."""
    return ValueError(f"{name} is unavailable")


def document(value):
    """Fixture text: a string is the raw document, anything else is JSON."""
    if isinstance(value, str):
        return value
    return json.dumps(value, ensure_ascii=False)


def project(module, request):
    real_load_policy = module.load_policy
    policy = request["policy"]
    inventory = request["inventory"]
    exhausted = request["exhausted_models"]
    with tempfile.TemporaryDirectory() as tmp:
        state = Path(tmp)
        if policy is not None:
            (state / POLICY_FILE).write_text(document(policy), encoding="utf-8")

        def load_policy(_path=None):
            if policy is None:
                raise fault("policy")
            return real_load_policy(state / POLICY_FILE)

        def active_exhausted(_state, _now):
            # The controller stores the set as a dict keyed by model; dispatch
            # only asks whether a model is in it, so a plain list of IDs answers
            # the same question.
            if exhausted is None:
                raise fault("exhaustion")
            if not isinstance(exhausted, (dict, list)):
                raise TypeError("exhaustion must be an object or an array")
            return dict(exhausted) if isinstance(exhausted, dict) else list(exhausted)

        # `dispatch_inventory` reads `<state_dir>/implementation-lanes.json`
        # with the real loader; a null inventory leaves it missing.
        if inventory is not None:
            (state / INVENTORY_FILE).write_text(document(inventory), encoding="utf-8")

        try:
            with patch.object(module, "load_policy", load_policy), patch.object(
                module, "active_exhausted", active_exhausted
            ):
                loaded_policy, lanes = module.dispatch_inventory(state, now=NOW)
                names = list(module.active_lanes(state, now=NOW))
        except (OSError, ValueError, TypeError, KeyError, AttributeError):
            loaded_policy, lanes, names = None, [], []

    return {
        "available": loaded_policy is not None,
        "policy": loaded_policy,
        "lanes": lanes,
        "active_lane_names": names,
    }


def main():
    if len(sys.argv) != 2:
        raise SystemExit("usage: generate_expected.py <path to Scripts directory>")
    module = load_module(Path(sys.argv[1]) / "free_implementation_lanes.py")
    fixtures = Path(__file__).resolve().parent
    for source in sorted(fixtures.glob("*.input.json")):
        request = json.loads(source.read_text(encoding="utf-8"))
        result = project(module, request)
        target = source.with_name(source.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main()
