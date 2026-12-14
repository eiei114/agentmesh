"""Evaluate the local Python authority against synthetic stdio requests."""
import importlib.util
import json
from pathlib import Path
import sys


def main():
    scripts = Path(sys.argv[1]).resolve()
    sys.path.insert(0, str(scripts))
    spec = importlib.util.spec_from_file_location(
        "review_thread_common", scripts / "review-thread-common.py"
    )
    source = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(source)
    fixture_dir = Path(__file__).resolve().parent

    # Keep the large boundary inputs reproducible rather than hand-counted.
    row = '\n' + source.MARKER + '{"id":"boundary"}'
    padding = 128 * 1024 - len(row.encode("utf-8"))
    boundary = 'é' * (padding // 2) + 'x' * (padding % 2) + row
    for name, output in [("utf8-exact-limit", boundary), ("utf8-over-limit", boundary + 'x')]:
        request = {"op": "native_verdicts", "output": output}
        (fixture_dir / f"{name}.input.json").write_text(
            json.dumps(request, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )

    for path in sorted(fixture_dir.rglob("*.input.json")):
        request = json.loads(path.read_text(encoding="utf-8"))
        op = request.pop("op")
        if op not in {"bot_thread", "native_verdicts", "digest", "fingerprint"}:
            raise ValueError(f"unexpected operation: {op}")
        result = getattr(source, op)(**request)
        expected = path.with_name(path.name.replace(".input.json", ".expected.json"))
        expected.write_text(
            json.dumps(result, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )


if __name__ == "__main__":
    main()
