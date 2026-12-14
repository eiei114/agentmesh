"""Generate synthetic expected results without running the steward CLI.

Every case is answered by `vault_steward.py` itself, never by hand. The module
is imported (its CLI never runs) and only the functions this crate ports are
called. `git` is needed for the two `list_conflicted_paths` cases: the module
reads unmerged paths from a real repository, so the generator builds a
throwaway one, records its `git status --porcelain` text as the request and the
module's own return value as the expected result. Nothing touches the vault.
"""

from __future__ import annotations

import json
import subprocess
import tempfile
from datetime import datetime
from pathlib import Path
from unittest import mock

import vault_steward
from vault_steward import BucketPlan, build_result

HERE = Path(__file__).resolve().parent
STEWARD = vault_steward


def git(root: Path, *args: str, check: bool = True) -> str:
    proc = subprocess.run(
        ["git", *args], cwd=root, capture_output=True, text=True, encoding="utf-8"
    )
    if check and proc.returncode:
        raise RuntimeError(proc.stderr.strip() or f"git {' '.join(args)} failed")
    return proc.stdout


def init_repo(root: Path) -> None:
    root.mkdir()
    git(root, "init", "-q", "-b", "main")
    git(root, "config", "user.name", "fixture")
    git(root, "config", "user.email", "fixture@example.test")
    git(root, "config", "commit.gpgsign", "false")
    for name in ("a.txt", "b.txt", "keep.txt"):
        (root / name).write_text("base\n", encoding="utf-8")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "base")


def conflicted_checkout(tmp: Path) -> tuple[str, list[str]]:
    """A merge that leaves UU, AA and modify/delete conflicts behind."""
    root = tmp / "conflicted"
    init_repo(root)
    git(root, "checkout", "-q", "-b", "side")
    (root / "a.txt").write_text("side\n", encoding="utf-8")
    (root / "b.txt").write_text("side edit\n", encoding="utf-8")
    (root / "c.txt").write_text("side\n", encoding="utf-8")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "side")
    git(root, "checkout", "-q", "main")
    (root / "a.txt").write_text("main\n", encoding="utf-8")
    (root / "b.txt").unlink()
    (root / "c.txt").write_text("main\n", encoding="utf-8")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "main")
    (root / "keep.txt").write_text("edited\n", encoding="utf-8")
    (root / "new.txt").write_text("untracked\n", encoding="utf-8")
    git(root, "merge", "side", check=False)
    return git(root, "status", "--porcelain"), STEWARD.list_conflicted_paths(root)


def clean_checkout(tmp: Path) -> tuple[str, list[str]]:
    """No unmerged entry: one modified and one untracked path only."""
    root = tmp / "clean"
    init_repo(root)
    (root / "keep.txt").write_text("edited\n", encoding="utf-8")
    (root / "new.txt").write_text("untracked\n", encoding="utf-8")
    return git(root, "status", "--porcelain"), STEWARD.list_conflicted_paths(root)


REPO_CASES = {
    "list-conflicted-paths-unmerged-merge": conflicted_checkout,
    "list-conflicted-paths-clean-checkout": clean_checkout,
}


def guarded(call):
    """The crate's error result for a Python `RuntimeError`."""
    try:
        return call()
    except RuntimeError as error:
        return {"error": {"kind": "failed", "message": str(error)}}


def frozen_datetime(moment: datetime):
    """A `datetime` whose `now()` is the request's own instant."""

    class FrozenDatetime(datetime):
        @classmethod
        def now(cls, tz=None):
            return moment if tz is None else moment.astimezone(tz)

    return FrozenDatetime


def push_deferred(request: dict):
    now = datetime.fromisoformat(request["now"])
    hours = float(request.get("guard_hours", STEWARD.PUSH_GUARD_HOURS))
    state = request.get("state") or {}
    with mock.patch.object(STEWARD, "PUSH_GUARD_HOURS", hours), mock.patch.object(
        STEWARD, "_read_push_state", return_value=state
    ), mock.patch.object(STEWARD, "datetime", frozen_datetime(now)):
        return STEWARD.push_deferred_reason(Path("/synthetic/vault"))


def build_result_expected(request: dict):
    plan = dict(request)
    plan["root"] = Path(plan["root"])
    plan["plans"] = [
        BucketPlan(entry["bucket_id"], tuple(entry["files"]), entry["message"])
        for entry in plan["plans"]
    ]
    return build_result(**plan)


def expected_for(request: dict, from_repo: dict[str, list[str]], case: str):
    op = request.get("op")
    if op is None:
        return build_result_expected(request)
    if op == "normalize_repo_path":
        return STEWARD.normalize_repo_path(request["path"])
    if op == "validate_repo_path":
        return guarded(
            lambda: STEWARD.validate_repo_path(Path(request["root"]), request["path"])
        )
    if op == "push_deferred_reason":
        return push_deferred(request)
    if op == "validate_worktree_scope":
        scope = request["scope"]
        return guarded(
            lambda: STEWARD.validate_worktree_scope(None if scope is None else set(scope))
        )
    if op == "list_conflicted_paths":
        return from_repo[case]
    if op == "format_integrate_failure":
        return STEWARD.format_integrate_failure(
            Path("."),
            request["detail"],
            conflicted_paths=request.get("conflicted") or [],
            rebase_aborted=request.get("rebase_aborted", False),
        )
    raise SystemExit(f"unknown op in a request: {op}")


def write_json(path: Path, value) -> None:
    text = json.dumps(value, indent=2, ensure_ascii=False) + "\n"
    path.write_text(text, encoding="utf-8", newline="\n")


def main():
    with tempfile.TemporaryDirectory(prefix="vault-steward-fixtures-") as tmp:
        captured = {name: build(Path(tmp)) for name, build in REPO_CASES.items()}
        from_repo = {name: expected for name, (_, expected) in captured.items()}
        for name, (porcelain, _) in captured.items():
            write_json(
                HERE / f"{name}.input.json",
                {"op": "list_conflicted_paths", "porcelain_text": porcelain},
            )
        for source in sorted(HERE.glob("*.input.json")):
            case = source.name.removesuffix(".input.json")
            request = json.loads(source.read_text(encoding="utf-8"))
            write_json(
                HERE / f"{case}.expected.json",
                expected_for(request, from_repo, case),
            )


if __name__ == "__main__":
    main()
