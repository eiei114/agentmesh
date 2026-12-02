"""Generate expected results from the original Python classifier."""

import json
from pathlib import Path
import sys


def main():
    sys.path.insert(0, str(Path(sys.argv[1]).resolve(strict=True)))
    from blocked import protected_reason

    for source in sorted(Path(__file__).parent.glob("*.input.json")):
        issue = json.loads(source.read_text(encoding="utf-8"))
        result = protected_reason(issue)
        target = source.with_name(source.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )


if __name__ == "__main__":
    main()
