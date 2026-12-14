"""Run only the deterministic functions from the vault oracle on fixtures."""

import json
import sys
from pathlib import Path


def main(scripts_dir: Path) -> None:
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(scripts_dir.resolve()))
    from dependabot import lock_updates, manifest_updates, version

    operations = {
        "version": version,
        "manifest_updates": manifest_updates,
        "lock_updates": lock_updates,
    }
    for path in sorted(Path(__file__).parent.rglob("*.input.json")):
        args = json.loads(path.read_text(encoding="utf-8"))
        oracle = operations[args.pop("op")]
        try:
            result = oracle(**args)
        except ValueError as exc:
            result = {"error": {"kind": "failed", "message": str(exc)}}
        path.with_name(path.name.replace(".input.json", ".expected.json")).write_text(
            json.dumps(result, ensure_ascii=True, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main(Path(sys.argv[1]))
