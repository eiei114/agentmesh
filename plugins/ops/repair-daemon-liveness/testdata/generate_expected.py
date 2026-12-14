"""Regenerate the expected JSON with the original decoders and a fake CLI."""

import importlib.util
import json
import sys
from pathlib import Path
from unittest.mock import patch


def main(source):
    spec = importlib.util.spec_from_file_location("repair_daemon_liveness", source)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load the Python oracle")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    for path in sorted(Path(__file__).resolve().parent.glob("*.input.json")):
        request = json.loads(path.read_text(encoding="utf-8"))
        operation, command = {
            "daemon_status": (module.daemon_status, ["daemon", "status"]),
            "local_runtime_online": (module.local_runtime_online, ["runtime", "list"]),
        }[request["operation"]]
        result = tuple(request[key] for key in ("exit_code", "stdout", "stderr"))
        with patch.object(module, "run_cli", return_value=result) as run_cli:
            output = operation("synthetic-cli", Path("."))
            run_cli.assert_called_once_with(
                ["synthetic-cli", *command, "--output", "json"], Path(".")
            )
        expected = path.with_name(path.name.replace(".input.json", ".expected.json"))
        expected.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected.name}")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
