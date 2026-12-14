"""Capture `review_work` and `worker_reserved` from the Python sentinel tick.

The harness replaces `run_step` with a synthetic receipt provider, so no vault
helper, `work-queue-fanout.py`, Multica CLI call, git command, file write or
Autopilot trigger runs. `review_work` receives the sentinel's own
`worker_reserved` bound to that provider, and its synthetic root is a made-up
path that never leaves the process.
"""

import importlib.util
import json
from pathlib import Path
import sys

TESTDATA = Path(__file__).resolve().parent
SYNTHETIC_ROOT = Path("/synthetic-vault-root")


def load_module(scripts_dir):
    scripts_dir = Path(scripts_dir).resolve(strict=True)
    sys.path.insert(0, str(scripts_dir))
    source = scripts_dir / "run-review-sentinel-tick.py"
    spec = importlib.util.spec_from_file_location("review_sentinel_tick", source)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {source}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def reserved(module, receipts):
    """The sentinel's reservation check fed the case's synthetic receipts."""
    remaining = iter(receipts)

    def step(root, script, *args, timeout=1800):
        receipt = next(remaining, None)
        if receipt is None:
            raise AssertionError("more probes than receipts")
        return receipt["exit"], receipt["stdout"], ""

    def is_reserved(row):
        return module.worker_reserved(SYNTHETIC_ROOT, row, step=step)

    return is_reserved


def output_for(module, request):
    return module.review_work(request["delivery"], reserved(module, request.get("reservations") or []))


def main():
    module = load_module(sys.argv[1])
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        # review_work reads the delivery dict; the probe count must match.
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
