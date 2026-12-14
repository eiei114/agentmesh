#!/usr/bin/env python3
"""Assert the CI focused Python suite lists every ``scripts/`` module.

The ``focused Python regression suite`` step in ``.github/workflows/ci.yml``
keeps hand-maintained file lists for ``python -m py_compile`` and
``python -m unittest``. A helper or test module added to ``scripts/`` and not
pasted into those lists is silently never compiled or run, so assert that:

* every ``scripts/test_*.py`` module is in the ``unittest`` list;
* every other ``scripts/*.py`` helper is in the ``py_compile`` list (test
  modules are compiled too);
* the compiled test modules and the ``unittest`` modules are the same set.

Only top-level ``scripts/*.py`` files are checked. No network or git calls.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

WORKFLOW = Path(".github/workflows/ci.yml")
STEP_NAME = "focused Python regression suite"
SCRIPTS_DIR = "scripts"


def extract_run_lines(workflow_text: str, step_name: str = STEP_NAME) -> list[str]:
    """Return the logical command lines of the named step's ``run: |`` block."""
    lines = workflow_text.splitlines()
    name_re = re.compile(r"^(?P<indent>\s*)-\s+name:\s*(?P<name>.+?)\s*$")
    start = None
    step_indent = 0
    for index, line in enumerate(lines):
        match = name_re.match(line)
        if match and match.group("name").strip("\"'") == step_name:
            start = index
            step_indent = len(match.group("indent"))
            break
    if start is None:
        raise ValueError(f"step {step_name!r} not found in workflow")

    run_indent = None
    body: list[str] = []
    in_run = False
    for line in lines[start + 1 :]:
        stripped = line.strip()
        indent = len(line) - len(line.lstrip())
        if not in_run:
            if stripped and indent <= step_indent:
                break  # next step began before any run block
            if re.match(r"^run:\s*[|>][-+]?\s*$", stripped):
                in_run = True
            elif stripped.startswith("run:"):
                return _join_continuations([stripped[len("run:") :].strip()])
            continue
        if not stripped:
            continue
        if run_indent is None:
            run_indent = indent
        if indent < run_indent:
            break
        body.append(line.strip())
    if not in_run:
        raise ValueError(f"step {step_name!r} has no run block")
    return _join_continuations(body)


def _join_continuations(lines: list[str]) -> list[str]:
    joined: list[str] = []
    current = ""
    for line in lines:
        if line.endswith("\\"):
            current += line[:-1].rstrip() + " "
            continue
        joined.append((current + line).strip())
        current = ""
    if current.strip():
        joined.append(current.strip())
    return joined


def _normalize(token: str) -> str:
    return token.strip("\"'").replace("\\", "/").removeprefix("./")


def command_files(commands: list[str], prefix: str) -> set[str]:
    """Union of the file arguments of every command starting with ``prefix``."""
    files: set[str] = set()
    for command in commands:
        if command.startswith(prefix + " ") or command == prefix:
            files.update(
                _normalize(token) for token in command[len(prefix) :].split() if not token.startswith("-")
            )
    return files


def check(workflow_text: str, script_names: list[str]) -> list[str]:
    commands = extract_run_lines(workflow_text)
    compiled = command_files(commands, "python -m py_compile")
    unittested = command_files(commands, "python -m unittest")

    tests = {f"{SCRIPTS_DIR}/{n}" for n in script_names if n.startswith("test_")}
    helpers = {f"{SCRIPTS_DIR}/{n}" for n in script_names if not n.startswith("test_")}

    problems: list[str] = []
    for path in sorted(tests - unittested):
        problems.append(f"{path}: test module missing from the CI python -m unittest list")
    for path in sorted((helpers | tests) - compiled):
        kind = "test module" if path in tests else "helper"
        problems.append(f"{path}: {kind} missing from the CI python -m py_compile list")
    compiled_tests = {p for p in compiled if Path(p).name.startswith("test_")}
    for path in sorted(compiled_tests - unittested):
        if path in tests:  # already reported as missing from unittest
            continue
        problems.append(f"{path}: compiled test module is not in the CI python -m unittest list")
    for path in sorted(unittested - compiled_tests):
        if path in tests:  # already reported as missing from py_compile
            continue
        problems.append(f"{path}: unittest module is not in the CI python -m py_compile list")
    return problems


def main(argv: list[str] | None = None) -> int:
    root = Path(argv[0]) if argv else Path.cwd()
    workflow = root / WORKFLOW
    try:
        text = workflow.read_text(encoding="utf-8")
        names = sorted(p.name for p in (root / SCRIPTS_DIR).glob("*.py"))
        problems = check(text, names)
    except (OSError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        print(f"{len(problems)} CI script list problem(s) in {WORKFLOW}", file=sys.stderr)
        return 1
    print(f"CI script lists cover all {len(names)} scripts/*.py modules")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
