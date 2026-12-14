#!/usr/bin/env python3
"""Regenerate parity results from the vault's vault-split-commit.py entry point.

The generator drives the Python implementation itself instead of restating its
logic: it imports `vault-split-commit.py`, patches `resolve_vault_root` and
`run_steward` on that module so nothing touches the vault, and records what
`main()` would pass, print and return for each request. The persist-hook cases
do the same with `vault_persist_hook.persist_vault_changes`.
"""
from __future__ import annotations

import importlib.util
import inspect
import io
import json
import os
import sys
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

TESTDATA = Path(__file__).resolve().parent
PLACEHOLDER_ROOT = Path("/synthetic/vault")

VAULT_SCRIPTS = Path(
    os.environ.get("VAULT_SCRIPTS")
    or Path.home() / "Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
)
ENTRY_PATH = VAULT_SCRIPTS / "vault-split-commit.py"
HOOK_PATH = VAULT_SCRIPTS / "vault_persist_hook.py"


def load_module(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader, path
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def run_entry(
    argv: list[str],
    *,
    steward_result: Any = None,
    audit_payload: Any = None,
) -> SimpleNamespace:
    """Run `vault-split-commit.py` main() with every side effect replaced."""
    entry = ENTRY
    root_calls: list[Any] = []
    steward_calls: list[dict[str, Any]] = []
    signature = inspect.signature(entry.run_steward)

    def fake_resolve_vault_root(explicit: Any = None, script_path: Any = None) -> Path:
        root_calls.append(explicit)
        return PLACEHOLDER_ROOT

    def fake_run_steward(root: Any, **kwargs: Any) -> Any:
        bound = signature.bind(root, **kwargs)
        bound.apply_defaults()
        steward_calls.append(dict(bound.arguments))
        return steward_result

    original_root = entry.COMMON.resolve_vault_root
    original_run = entry.run_steward
    original_argv = sys.argv
    stub = ModuleType("vault_stale_diff_audit")
    stub.audit_vault_stale_diff = lambda root: audit_payload  # type: ignore[attr-defined]
    saved_stub = sys.modules.get("vault_stale_diff_audit")

    entry.COMMON.resolve_vault_root = fake_resolve_vault_root
    entry.run_steward = fake_run_steward
    sys.modules["vault_stale_diff_audit"] = stub
    sys.argv = ["vault-split-commit.py", *argv]
    stdout = io.StringIO()
    stderr = io.StringIO()
    try:
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = entry.main()
    finally:
        entry.COMMON.resolve_vault_root = original_root
        entry.run_steward = original_run
        sys.argv = original_argv
        if saved_stub is None:
            sys.modules.pop("vault_stale_diff_audit", None)
        else:
            sys.modules["vault_stale_diff_audit"] = saved_stub
    return SimpleNamespace(
        code=code,
        stdout=stdout.getvalue(),
        stderr=stderr.getvalue(),
        root_argument=root_calls[0] if root_calls else None,
        steward=steward_calls[0] if steward_calls else None,
    )


def steward_projection(root_argument: Any, arguments: dict[str, Any]) -> dict[str, Any]:
    paths = arguments["paths"]
    return {
        "root": root_argument,
        "dry_run": arguments["dry_run"],
        "apply": arguments["apply"],
        "push": arguments["push"],
        "trigger": arguments["trigger"],
        "record_feedback": arguments["record_feedback"],
        "push_now": arguments["push_now"],
        "paths": list(paths) if paths is not None else None,
        "co_author": arguments["co_author"],
    }


def run_main(argv: list[str], **kwargs: Any) -> SimpleNamespace:
    return run_entry(argv, **kwargs)


STEWARD_PLACEHOLDER = {
    "branch": "main",
    "buckets": [],
    "excluded": [],
    "commits": [],
    "pushed": False,
    "push_deferred": False,
    "push_target": None,
    "skipped_reason": None,
    "error": None,
}


def plan_invocation(request: dict[str, Any]) -> Any:
    run = run_main(
        request["args"],
        steward_result=STEWARD_PLACEHOLDER,
        # `--audit-stale` never projects a steward call; give the audit import
        # a placeholder payload so main() can finish.
        audit_payload={"stale": False, "eligible_path_count": 0, "stale_paths": []},
    )
    if run.steward is not None:
        return steward_projection(run.root_argument, run.steward)
    if run.code == 2:
        return {"error": {"kind": "invalid_request", "message": run.stderr.strip()}}
    return None


def exit_code(request: dict[str, Any]) -> Any:
    return run_main(["--dry-run"], steward_result=request["result"]).code


def render_text(request: dict[str, Any]) -> Any:
    run = run_main(["--dry-run"], steward_result=request["result"])
    return {"stdout": run.stdout, "stderr": run.stderr}


def render_audit_text(request: dict[str, Any]) -> Any:
    return run_main(["--audit-stale"], audit_payload=request["payload"]).stdout


def audit_exit_code(request: dict[str, Any]) -> Any:
    # `--json` keeps the render out of the way: main() still returns the same
    # `1 if stale_payload.get("stale") else 0` status.
    return run_main(
        ["--audit-stale", "--json"], audit_payload=request["payload"]
    ).code


def persist_request(request: dict[str, Any]) -> Any:
    hook = HOOK
    root_calls: list[Any] = []
    steward_calls: list[dict[str, Any]] = []
    signature = inspect.signature(hook.run_steward)

    def fake_resolve_vault_root(explicit: Any = None, script_path: Any = None) -> Path:
        root_calls.append(explicit)
        return PLACEHOLDER_ROOT

    def fake_run_steward(root: Any, **kwargs: Any) -> Any:
        bound = signature.bind(root, **kwargs)
        bound.apply_defaults()
        steward_calls.append(dict(bound.arguments))
        return {"branch": "main"}

    arguments = {key: value for key, value in request.items() if key != "op"}
    original_root = hook.resolve_vault_root
    original_run = hook.run_steward
    hook.resolve_vault_root = fake_resolve_vault_root
    hook.run_steward = fake_run_steward
    try:
        hook.persist_vault_changes(**arguments)
    finally:
        hook.resolve_vault_root = original_root
        hook.run_steward = original_run
    if not steward_calls:
        return None
    return steward_projection(
        root_calls[0] if root_calls else None, steward_calls[0]
    )


RUNNERS = {
    "plan_invocation": plan_invocation,
    "exit_code": exit_code,
    "render_text": render_text,
    "render_audit_text": render_audit_text,
    "audit_exit_code": audit_exit_code,
    "persist_request": persist_request,
}


def main() -> None:
    for input_path in sorted(TESTDATA.glob("*.input.json")):
        request = json.loads(input_path.read_text(encoding="utf-8"))
        expected = RUNNERS[request["op"]](request)
        output_path = input_path.with_name(
            input_path.name.removesuffix(".input.json") + ".expected.json"
        )
        with output_path.open("w", encoding="utf-8", newline="\n") as output_file:
            output_file.write(json.dumps(expected, ensure_ascii=False, indent=2) + "\n")
        print(output_path.name)


ENTRY = load_module("vault_split_commit_entry", ENTRY_PATH)
HOOK = load_module("vault_persist_hook_entry", HOOK_PATH)

if __name__ == "__main__":
    main()
