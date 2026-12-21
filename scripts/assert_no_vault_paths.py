#!/usr/bin/env python3
"""Fail if vault working-copy paths are tracked in the repository.

Lists tracked files with ``git ls-files`` (no network) and rejects any path
under ``4_Project/`` or the root-level ``Requests/`` directory.
"""

from __future__ import annotations

import argparse
import subprocess
import sys

FORBIDDEN_PREFIXES = ("4_Project/", "Requests/")


def tracked_paths(root: str) -> list[str]:
    result = subprocess.run(
        ["git", "-C", root, "ls-files", "-z"],
        check=True,
        capture_output=True,
    )
    return [p for p in result.stdout.decode("utf-8", "surrogateescape").split("\0") if p]


def offending_paths(paths: list[str]) -> list[str]:
    return [p for p in paths if p.startswith(FORBIDDEN_PREFIXES)]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", default=".", help="git repository directory to check")
    args = parser.parse_args(argv)
    try:
        paths = tracked_paths(args.root)
    except (subprocess.CalledProcessError, OSError) as error:
        print(f"error: cannot list tracked files in {args.root}: {error}", file=sys.stderr)
        return 2
    hits = offending_paths(paths)
    for path in hits:
        print(path)
    if hits:
        print(
            f"error: {len(hits)} vault path(s) are tracked; remove them from git "
            "(4_Project/ and root Requests/ belong to the vault, not this repo)",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
