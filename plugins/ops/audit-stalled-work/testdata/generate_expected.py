"""Generate expected results from the original Python diagnostics.

Usage:
    python -B plugins/ops/audit-stalled-work/testdata/generate_expected.py \
        "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"

Each `*.input.json` is one request object (`issue`, `runs`, `reason`, optional
`limit`). The expected document is the same JSON the stdio binary writes.
"""

import importlib.util
import json
from pathlib import Path
import sys


def load_module(scripts_dir: Path):
    sys.path.insert(0, str(scripts_dir))
    path = scripts_dir / "audit-stalled-work.py"
    spec = importlib.util.spec_from_file_location("audit_stalled_work", path)
    if spec is None or spec.loader is None:
        raise SystemExit(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def main() -> None:
    scripts = Path(sys.argv[1]).resolve(strict=True)
    module = load_module(scripts)
    here = Path(__file__).parent

    for source in sorted(here.glob("*.input.json")):
        request = json.loads(source.read_text(encoding="utf-8"))
        run = module.latest_run(request["runs"])
        result = {
            "latest_run": run,
            "output_excerpt": module.run_output_excerpt(
                run, limit=request.get("limit", 240)
            ),
            "root_cause": module.infer_root_cause(
                request["issue"], run, request["reason"]
            ),
        }
        target = source.with_name(source.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, ensure_ascii=False) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main()
