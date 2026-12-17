"""Generate parity outputs from the owner vault's agentmesh_backlog_promoter_config.py.

Each `<name>.input.json` is a stdio request with an `op` field (`load_config` or
`default_config_path`). This script calls the matching Python function directly
and writes `<name>.expected.json`. It never runs a Multica command, never runs
the vault's `mise` pin, reads no vault file and writes only the expectation
files.

The Python module reads a config file and resolves `~` from the environment.
The port takes the TOML text and a `home` directory in the request instead, so
the generator feeds the module a stub path that returns the request's text and
replaces the module's `Path` with a POSIX path class whose `expanduser` uses the
request's `home`. That keeps the expectations independent of the OS the
generator runs on: path strings are POSIX, and `/x` is absolute everywhere.
Everything else, including every message and default, is the module's own code.

Outcomes the Rust crate reports through the kit's error shape are mapped here:

* malformed TOML (`tomllib.TOMLDecodeError`) and any other non-`ConfigError`
  exception become `{"error": {"kind": "failed", "message": ...}}`;
* a request that is not an object, has no or an unknown `op`, or lacks a string
  field becomes `{"error": {"kind": "invalid_request", "message": ...}}`.
"""

import argparse
import dataclasses
import importlib.util
import json
import sys
import tomllib
from pathlib import Path, PurePosixPath

TESTDATA = Path(__file__).resolve().parent

DEFAULT_SOURCE = (
    Path.home()
    / "Projects"
    / "Notes"
    / "obsidian-note"
    / "4_Project"
    / "Multica-Agent-Strategy"
    / "Scripts"
    / "agentmesh_backlog_promoter_config.py"
)

MSG_INVALID_TOML = "config is not valid TOML"
MSG_UNEXPECTED_TYPE = "config value has an unexpected type or format"
MSG_NO_HOME = "cannot expand `~`: home directory is not available"


class NoHome(RuntimeError):
    pass


class SynthPath(PurePosixPath):
    """POSIX path semantics with `expanduser` driven by `SynthPath.home`."""

    home = None

    def expanduser(self):
        first = self.parts[0] if self.parts else ""
        if self.drive or self.root or first[:1] != "~":
            return self
        if first != "~" or SynthPath.home is None:
            raise NoHome("Could not determine home directory.")
        homedir = SynthPath.home.rstrip("/") or "/"
        return SynthPath(homedir, *self.parts[1:])


class StubFile:
    def __init__(self, text):
        self.text = text

    def read_text(self, encoding="utf-8"):
        return self.text


def load_module(path):
    spec = importlib.util.spec_from_file_location("agentmesh_backlog_promoter_config", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"could not load source module: {path}")
    module = importlib.util.module_from_spec(spec)
    # The module defines dataclasses, which look the module up by name.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    module.Path = SynthPath
    return module


def invalid(message):
    return {"error": {"kind": "invalid_request", "message": message}}


def config_document(config):
    document = dataclasses.asdict(config)
    for key in ("agentmesh_root", "app_manifest", "pin_file"):
        document[key] = str(document[key])
    document["dual_run_enabled"] = config.dual_run_enabled
    return document


def output_for(module, request):
    if not isinstance(request, dict):
        return invalid("request must be a JSON object")
    op = request.get("op")
    if not isinstance(op, str):
        return invalid("op must be a string")
    if op == "load_config":
        text = request.get("toml_text")
        if not isinstance(text, str):
            return invalid("toml_text must be a string")
        home = request.get("home")
        if home is not None and not isinstance(home, str):
            return invalid("home must be a string")
        SynthPath.home = home
        try:
            config = module.load_config(StubFile(text))
        except module.ConfigError as err:
            return {"ok": False, "error": {"type": "ConfigError", "message": str(err)}}
        except tomllib.TOMLDecodeError:
            return {"error": {"kind": "failed", "message": MSG_INVALID_TOML}}
        except NoHome:
            return {"error": {"kind": "failed", "message": MSG_NO_HOME}}
        except (AttributeError, TypeError, ValueError, OverflowError):
            return {"error": {"kind": "failed", "message": MSG_UNEXPECTED_TYPE}}
        return {"ok": True, "config": config_document(config)}
    if op == "default_config_path":
        vault_root = request.get("vault_root")
        if not isinstance(vault_root, str):
            return invalid("vault_root must be a string")
        return {"path": str(module.default_config_path(SynthPath(vault_root)))}
    return invalid(f"unknown op: {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source",
        nargs="?",
        type=Path,
        default=DEFAULT_SOURCE,
        help="path to the vault's agentmesh_backlog_promoter_config.py",
    )
    args = parser.parse_args()
    module = load_module(args.source.resolve())
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        output = output_for(module, request)
        expected_path = input_path.with_name(
            input_path.name.removesuffix(".input.json") + ".expected.json"
        )
        expected_path.write_text(
            json.dumps(output, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
        print(f"generated {expected_path.name}")


if __name__ == "__main__":
    main()
