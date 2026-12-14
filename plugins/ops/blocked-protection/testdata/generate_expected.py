"""Generate expected results from the original Python functions."""

import json
from pathlib import Path
import sys

# `blocked.py` reads `issue["id"]` (KeyError). The Rust port reports that as an
# invalid_request document instead, so that one expected file is fixed text.
MISSING_ID = {
    "error": {"kind": "invalid_request", "message": "issue.id is required"}
}


def main():
    sys.path.insert(0, str(Path(sys.argv[1]).resolve(strict=True)))
    from blocked import fingerprint, protected_reason

    for source in sorted(Path(__file__).parent.glob("*.input.json")):
        request = json.loads(source.read_text(encoding="utf-8"))
        if isinstance(request, dict) and request.get("op") == "fingerprint":
            if "id" not in request["issue"]:
                result = MISSING_ID
            else:
                result = fingerprint(
                    request["issue"],
                    request["dependencies"],
                    request["runs"],
                    request["prs"],
                )
        else:
            result = protected_reason(request)
        target = source.with_name(source.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )


if __name__ == "__main__":
    main()
