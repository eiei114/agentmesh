"""Generate expected results from the original Python functions."""

import json
from pathlib import Path
import sys

# `blocked.py` reads `issue["id"]`, which raises KeyError. The Rust port reports
# that as an invalid_request document, so the generator calls the Python
# function and translates its KeyError into that document.
MISSING_ID = {
    "error": {"kind": "invalid_request", "message": "issue.id is required"}
}


def main():
    sys.path.insert(0, str(Path(sys.argv[1]).resolve(strict=True)))
    from blocked import fingerprint, protected_reason

    for source in sorted(Path(__file__).parent.rglob("*.input.json")):
        request = json.loads(source.read_text(encoding="utf-8"))
        if isinstance(request, dict) and request.get("op") == "fingerprint":
            try:
                result = fingerprint(
                    request["issue"],
                    request["dependencies"],
                    request["runs"],
                    request["prs"],
                )
            except KeyError as err:
                if err.args != ("id",):
                    raise
                result = MISSING_ID
        elif isinstance(request, dict) and request.get("op") == "protected_reason":
            result = protected_reason(request["issue"])
        else:
            result = protected_reason(request)
        target = source.with_name(source.name.replace(".input.json", ".expected.json"))
        target.write_text(
            json.dumps(result, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )


if __name__ == "__main__":
    main()
