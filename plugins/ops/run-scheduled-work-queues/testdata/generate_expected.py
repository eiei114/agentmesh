"""Capture the work-queue tick coalescing decision from the Python controller.

Each fixture supplies the previous state file text (`state_text`, or no
`state_text` at all when the file is unreadable) and an explicit `now`. The
harness writes that text to a throwaway file in a temporary directory, then
calls `coalesced_or_run` with a fake `tick` that raises. A tick that Python
coalesces returns the real coalesced dictionary; a tick that Python would run
surfaces the fake's exception, which the harness records as `null`.

So no real tick is dispatched, no controller state is written, and no Multica
resource is looked up. Usage:

    python plugins/ops/run-scheduled-work-queues/testdata/generate_expected.py \
        "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
"""

import importlib.util
import json
from datetime import datetime
from pathlib import Path
import sys
import tempfile

TESTDATA = Path(__file__).resolve().parent


class TickWouldRun(Exception):
    """Raised by the fake tick when Python decides this tick must run."""


def load_module(scripts_dir):
    scripts_dir = Path(scripts_dir).resolve(strict=True)
    sys.path.insert(0, str(scripts_dir))
    source = scripts_dir / "run-scheduled-work-queues.py"
    spec = importlib.util.spec_from_file_location("run_scheduled_work_queues", source)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {source}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def output_for(module, request, root):
    """Return the coalesced dictionary, or None when the tick would run."""
    state_path = root / "last.json"
    state_path.unlink(missing_ok=True)
    state_text = request.get("state_text")
    if state_text is not None:
        state_path.write_text(state_text, encoding="utf-8", newline="")

    def fake_tick(_root):
        raise TickWouldRun

    now = datetime.fromisoformat(request["now"])
    try:
        return module.coalesced_or_run(
            root, path=state_path, tick=fake_tick, now=now
        )
    except TickWouldRun:
        return None


def main():
    module = load_module(sys.argv[1])
    with tempfile.TemporaryDirectory(prefix="run-scheduled-work-queues-") as folder:
        root = Path(folder)
        for source in sorted(TESTDATA.glob("*.input.json")):
            request = json.loads(source.read_text(encoding="utf-8"))
            output = output_for(module, request, root)
            target = source.with_name(
                source.name.removesuffix(".input.json") + ".expected.json"
            )
            target.write_text(
                json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
                newline="\n",
            )
            print(f"generated {target.name}")


if __name__ == "__main__":
    main()
