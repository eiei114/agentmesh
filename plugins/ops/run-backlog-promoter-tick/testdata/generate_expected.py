#!/usr/bin/env python3
"""Generate `*.expected.json` by running the vault's tick controller itself.

Each fixture is one tick summary request: for every stage the tick runs, the
step's `exit` code and its `stdout`/`stderr` text, plus `drain_active`. This
script calls the real `run_tick` from
`run-backlog-promoter-tick.py`, passing a fake step that returns the request's
collected streams instead of running anything. No subprocess is started, the
selector is never invoked, and nothing is promoted or written.

Nothing is read from the vault besides the module and the sibling modules it
imports: the step results, the drain state and the fake step's behaviour are
already in the request.

Usage, from the repository root:

    python plugins/ops/run-backlog-promoter-tick/testdata/generate_expected.py \
        "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

TESTDATA = Path(__file__).resolve().parent

# Stage name in a fixture -> the script `run_tick` passes to its `step`.
STAGE_BY_SCRIPT = {
    "compact-issue-metadata.py": "metadata_compact",
    "normalize-issue-contract.py": "contract_normalize",
    "reconcile-review-queue.py": "review_reconcile",
    "audit-review-coverage.py": "review_coverage",
    "run-sdk-codemods.py": "sdk_codemod",
    "seed-dependency-repairs.py": "supply_topup",
    "run-backlog-promoter-selector.py": "selector",
    "apply-backlog-promotions.py": "apply",
}


def load_module(scripts_dir: Path):
    scripts_dir = scripts_dir.resolve(strict=True)
    sys.path.insert(0, str(scripts_dir))
    source = scripts_dir / "run-backlog-promoter-tick.py"
    spec = importlib.util.spec_from_file_location("run_backlog_promoter_tick", source)
    if spec is None or spec.loader is None:
        raise SystemExit(f"could not load {source}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def make_step(request):
    """A fake step that returns the request's collected result for each stage."""
    stages = request["steps"]

    def step(root, script, *args):
        stage = STAGE_BY_SCRIPT[script]
        if stage not in stages:
            raise SystemExit(f"fixture is missing the {stage} stage")
        result = stages[stage]
        return (result["exit"], result.get("stdout") or "", result.get("stderr") or "")

    return step


def main() -> int:
    module = load_module(Path(sys.argv[1]))
    cases = sorted(TESTDATA.glob("*.input.json"))
    if not cases:
        raise SystemExit(f"no input files in {TESTDATA}")
    for case in cases:
        request = json.loads(case.read_text(encoding="utf-8"))
        result = module.run_tick(
            Path("."),
            step=make_step(request),
            drain_active=request.get("drain_active") is True,
        )
        target = case.with_name(case.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {target.name}")
    print(f"wrote {len(cases)} expected files from {sys.argv[1]}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
