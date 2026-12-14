"""Regenerate synthetic fixtures from the vault's read-only selector."""

import importlib.util
import json
import sys
from pathlib import Path


def main():
    script_path = Path(sys.argv[1])
    spec = importlib.util.spec_from_file_location("plan_seeds", script_path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    for fixture in sorted(Path(__file__).resolve().parent.glob("*.input.json")):
        request = json.loads(fixture.read_text(encoding="utf-8"))
        result = module.select_starved(**request)
        expected = fixture.with_name(fixture.name.replace(".input.json", ".expected.json"))
        expected.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n",
                            encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
