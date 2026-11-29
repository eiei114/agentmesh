"""Regenerate expected JSON by calling only the vault module's pure functions."""

import importlib.util
import json
import sys
from pathlib import Path


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source.parent))
    spec = importlib.util.spec_from_file_location("harvest_review_handoff", source)
    oracle = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(oracle)
    for case in sorted(Path(__file__).parent.glob("*.input.json")):
        req = json.loads(case.read_text(encoding="utf-8"))
        if req["operation"] == "handoff_cooldown_hours":
            expected = oracle.handoff_cooldown_hours(req["issue"])
        elif req["operation"] == "should_skip_handoff_check":
            expected = oracle.should_skip_handoff_check(
                req["issue"],
                now=oracle.parse_now(req["now"]),
                current_pr_head_sha=req.get("current_pr_head_sha"),
            )
        else:
            raise ValueError(req["operation"])
        out = case.with_name(case.name.replace(".input.json", ".expected.json"))
        out.write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
