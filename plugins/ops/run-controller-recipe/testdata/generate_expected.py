"""Capture the `workflow-audit` result projection from the Python recipe.

The harness replaces the recipe context's `script()` and `record()` calls with
the synthetic payloads in each input file, so no collector, audit script,
Multica CLI call or write is executed. `ctx.apply` stays false, which is how the
recipe runs when it is not applying changes.
"""

import importlib.util
import json
from pathlib import Path
import sys

TESTDATA = Path(__file__).resolve().parent


def load_module(scripts_dir):
    scripts_dir = Path(scripts_dir).resolve(strict=True)
    sys.path.insert(0, str(scripts_dir))
    source = scripts_dir / "run-controller-recipe.py"
    spec = importlib.util.spec_from_file_location("controller_recipes", source)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {source}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def output_for(module, request):
    scripted = {
        "audit-stalled-work.py": request["stalled"],
        "audit-workflow-health.py": request["health"],
        "audit-execution-lane-health.py": request["lane"],
    }
    recorded = {
        "stalled-work-audit": request["metrics_records"][0],
        "workflow-health-audit": request["metrics_records"][1],
    }

    class FakeContext:
        """Synthetic payload provider; performs no work of its own."""

        root = Path("/synthetic-vault-root")
        apply = False

        def script(self, name, *args):
            return scripted[name]

        def record(self, controller, data):
            return recorded[controller]

    return module.workflow_audit(FakeContext())


def main():
    module = load_module(sys.argv[1])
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
