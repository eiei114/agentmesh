"""Regenerate offline renderer fixtures from the original Python functions."""

import argparse
import json
import runpy
import sys
from datetime import date
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="path to update-eiei114-profile-npm.py")
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    module = runpy.run_path(str(args.source))
    fixtures = Path(__file__).resolve().parent
    for input_path in sorted(fixtures.glob("*.input.json")):
        request = json.loads(input_path.read_bytes())
        request["as_of"] = date.fromisoformat(request["as_of"])
        request["rows"] = [module["PackageRow"](**row) for row in request["rows"]]
        markdown = module["render_section"](**request)
        output = input_path.with_name(input_path.name.replace(".input.json", ".expected.json"))
        output.write_bytes((json.dumps(markdown, ensure_ascii=False) + "\n").encode("utf-8"))


if __name__ == "__main__":
    main()
