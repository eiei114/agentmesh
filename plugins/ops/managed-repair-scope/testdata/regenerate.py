#!/usr/bin/env python3
"""Regenerate this crate's parity fixtures from the vault's Python module.

Every `*.expected.json` file is the Python implementation's own return value for
the matching `*.input.json` request. Nothing here is written by hand.

Usage, from the agentmesh repository root:

```sh
python plugins/ops/managed-repair-scope/testdata/regenerate.py \
  --implementation "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/autopilot_common.py"
```

The script imports `autopilot_common.py` by path with `importlib`, so the
module's own directory (`Scripts/`) joins `sys.path` and its `repo_identity`
import resolves to the vault module. No controller, Multica call, git command
or release step runs: every input is synthetic and already loaded.

`managed_repair_scope_blockers` takes a `completed` callback in Python and a
`completed` map in this port, so the generator rebuilds that callback from the
same synthetic run payloads it writes as `worker_runs_completed` cases. The
Python call therefore answers each row exactly as a live `issue runs` lookup
would, without calling the CLI.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

# -- synthetic rows -------------------------------------------------------
PROJECT = "synthetic-project"
SOURCE_ID = "synthetic-parent"
PR_URL = "https://github.com/synthetic-owner/synthetic-repo/pull/11"
CREATED_OLD = "2026-01-10T01:00:00Z"
CREATED_NEW = "2026-01-11T01:00:00Z"


class _Remove:
    """Marker: drop this metadata key instead of setting it."""


REMOVE = _Remove()


def repair(
    issue_id,
    *,
    status="backlog",
    project=PROJECT,
    created=CREATED_NEW,
    assignee_type=None,
    metadata=None,
):
    """One managed-repair row, shaped like `repair()` in the Python test."""
    meta = {
        "work_owner": "ai",
        "task_kind": "review_fix",
        "source_issue_id": SOURCE_ID,
        "source_pr_url": PR_URL,
        "dedupe_key": f"managed-review-fix:{SOURCE_ID}:{issue_id}",
    }
    for key, value in (metadata or {}).items():
        if value is REMOVE:
            meta.pop(key, None)
        else:
            meta[key] = value
    row = {
        "id": issue_id,
        "identifier": issue_id,
        "status": status,
        "project_id": project,
        "created_at": created,
        "metadata": meta,
    }
    if assignee_type is not None:
        row["assignee_type"] = assignee_type
    return row


def issue(**metadata):
    return {"metadata": metadata}


NEW = repair("repair-new")
OLD = repair("repair-old", status="in_review", created=CREATED_OLD)

RUNS_COMPLETED = {"runs": [{"status": "completed", "started_at": "2026-01-10T02:00:00Z"}]}
RUNS_STILL_RUNNING = {
    "runs": [
        {"status": "completed", "started_at": "2026-01-10T02:00:00Z"},
        {"status": "running", "started_at": "2026-01-10T03:00:00Z"},
    ]
}

PARENT_METADATA = {"work_owner": "ai", "pr_url": PR_URL}


def parent(**metadata):
    meta = dict(PARENT_METADATA)
    for key, value in metadata.items():
        if value is REMOVE:
            meta.pop(key, None)
        else:
            meta[key] = value
    return {
        "id": SOURCE_ID,
        "identifier": SOURCE_ID,
        "status": "in_review",
        "project_id": PROJECT,
        "metadata": meta,
    }


def parent_repair():
    """`NEW` with its own parent-PR pointer, as the parent-waiter test sets it."""
    row = json.loads(json.dumps(NEW))
    row["metadata"]["pr_url"] = PR_URL
    row["metadata"]["repair_artifact_contract"] = "parent_pr"
    return row


def with_metadata(row, **updates):
    clone = json.loads(json.dumps(row))
    for key, value in updates.items():
        if value is REMOVE:
            clone["metadata"].pop(key, None)
        elif key in ("id", "identifier", "status", "project_id", "created_at", "assignee_type"):
            clone[key] = value
        else:
            clone["metadata"][key] = value
    return clone


def load(implementation: Path):
    sys.path.insert(0, str(implementation.parent))
    spec = importlib.util.spec_from_file_location("autopilot_common", implementation)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class Generator:
    def __init__(self, common) -> None:
        self.common = common
        self.cases = 0
        self.completed = {}

    # -- request dispatch -------------------------------------------------
    def compute(self, request: dict):
        op = request["op"]
        if op == "issue_signatures":
            return self.common.issue_signatures(request["issue"])
        if op == "parse_pr_url":
            parsed = self.common.parse_pr_url(request["url"])
            return None if parsed is None else list(parsed)
        if op == "same_pr_url":
            return self.common._same_pr_url(request["a"], request["b"])
        if op == "worker_runs_completed":
            return self.common.worker_runs_completed(request["raw"])
        if op == "managed_repair_scope_blockers":
            completed = request["completed"]

            def lookup(other):
                ref = str(other.get("identifier") or other.get("id"))
                return completed.get(ref, False)

            return self.common.managed_repair_scope_blockers(
                request["issue"], request["active_issues"], lookup
            )
        raise SystemExit(f"unknown op {op!r}")

    def runs(self, issue_id: str, raw: dict) -> None:
        """Record one worker-runs payload as both a case and a lookup answer."""
        self.completed[issue_id] = self.common.worker_runs_completed(raw)

    def case(self, name: str, request: dict) -> None:
        expected = self.compute(request)
        write(name, request, expected)
        self.cases += 1

    def blockers(self, name: str, issue_row: dict, active: list) -> None:
        self.case(
            name,
            {
                "op": "managed_repair_scope_blockers",
                "issue": issue_row,
                "active_issues": active,
                "completed": self.completed,
            },
        )


def write(name: str, request: dict, expected) -> None:
    (HERE / f"{name}.input.json").write_text(
        json.dumps(request, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    (HERE / f"{name}.expected.json").write_text(
        json.dumps(expected, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )


def signatures(gen: Generator) -> None:
    # test_issue_signatures_scope_precedence.py
    gen.case("signatures-empty", {"op": "issue_signatures", "issue": issue()})
    for week in (32, 33, 34):
        gen.case(
            f"signatures-same-scope-key-week-{week}",
            {
                "op": "issue_signatures",
                "issue": issue(
                    scheduled_task_family="weekly-fixture-family",
                    scheduled_task_scope="synthetic-scope",
                    same_scope_key=f"weekly-fixture-family:synthetic-scope:2026-W{week}",
                ),
            },
        )
    gen.case(
        "signatures-family-scope-fallback",
        {
            "op": "issue_signatures",
            "issue": issue(
                scheduled_task_family="weekly-fixture-family",
                scheduled_task_scope="synthetic-scope",
            ),
        },
    )
    gen.case(
        "signatures-family-without-scope",
        {"op": "issue_signatures", "issue": issue(scheduled_task_family="weekly-fixture-family")},
    )
    gen.case(
        "signatures-same-scope-key-empty-string",
        {
            "op": "issue_signatures",
            "issue": issue(
                same_scope_key="",
                scheduled_task_family="weekly-fixture-family",
                scheduled_task_scope="synthetic-scope",
            ),
        },
    )
    # The order of the appended signatures, and Python's stripping of pr_url.
    gen.case(
        "signatures-full-order",
        {
            "op": "issue_signatures",
            "issue": issue(
                same_scope_key="weekly-fixture-family:synthetic-scope:2026-W32",
                source_issue_id=SOURCE_ID,
                pr_url=f"  {PR_URL}\n",
            ),
        },
    )
    gen.case(
        "signatures-pr-url-only",
        {"op": "issue_signatures", "issue": issue(pr_url=PR_URL)},
    )
    gen.case(
        "signatures-pr-url-stripped",
        {"op": "issue_signatures", "issue": issue(pr_url="\t" + PR_URL + "  ")},
    )
    # The `issue` wrapper and packed metadata, both read by `metadata()`.
    gen.case(
        "signatures-issue-wrapper",
        {
            "op": "issue_signatures",
            "issue": {"issue": {"metadata": {"source_issue_id": SOURCE_ID}}},
        },
    )
    gen.case(
        "signatures-packed-metadata",
        {
            "op": "issue_signatures",
            "issue": {"metadata": json.dumps({"same_scope_key": "scope-a"})},
        },
    )
    gen.case(
        "signatures-packed-boolean-scope-key",
        {
            "op": "issue_signatures",
            "issue": {"metadata": {"same_scope_key": "true"}},
        },
    )


def pull_urls(gen: Generator) -> None:
    # parse_pr_url / _same_pr_url, the two helpers the exemptions compare with.
    for name, url in [
        ("parse-pr-url-standard", PR_URL),
        ("parse-pr-url-embedded-in-prose", f"see {PR_URL} for details"),
        ("parse-pr-url-no-scheme", "github.com/synthetic-owner/synthetic-repo/pull/42"),
        ("parse-pr-url-ssh-remote", "git@github.com:synthetic-owner/synthetic-repo/pull/42"),
        ("parse-pr-url-host-case", "https://GitHub.com/synthetic-owner/synthetic-repo/pull/42"),
        ("parse-pr-url-dot-git-name", "https://github.com/synthetic-owner/synthetic-repo.git/pull/14"),
        ("parse-pr-url-issue-path", "https://github.com/synthetic-owner/synthetic-repo/issues/42"),
        ("parse-pr-url-extra-segment", "https://github.com/synthetic-owner/synthetic-repo/tree/x/pull/42"),
        ("parse-pr-url-files-suffix", "https://github.com/synthetic-owner/synthetic-repo/pull/42/files"),
        (
            "parse-pr-url-first-of-two",
            "https://github.com/synthetic-owner/synthetic-repo/pull/42 "
            "https://github.com/synthetic-owner/synthetic-repo/pull/43",
        ),
        ("parse-pr-url-missing-number", "https://github.com/synthetic-owner/synthetic-repo/pull/"),
        ("parse-pr-url-trailing-slash", "https://github.com/synthetic-owner/synthetic-repo/pull/42/"),
        ("parse-pr-url-empty", ""),
        ("parse-pr-url-slash-before-pull", "https://github.com/synthetic-owner//pull/42"),
    ]:
        gen.case(name, {"op": "parse_pr_url", "url": url})

    renamed_old = "https://github.com/eiei114/agentmesh-private/pull/7"
    renamed_new = "https://github.com/eiei114/agentmesh/pull/7"
    for name, a, b in [
        ("same-pr-url-identical", PR_URL, PR_URL),
        ("same-pr-url-different-number", PR_URL, PR_URL + "0"),
        ("same-pr-url-trailing-slash", PR_URL, PR_URL + "/"),
        ("same-pr-url-host-case", "https://GitHub.com/x/y/pull/7", "https://github.com/x/y/pull/7"),
        ("same-pr-url-dot-git-name", "https://github.com/x/y.git/pull/7", "https://github.com/x/y/pull/7"),
        ("same-pr-url-renamed-repo", renamed_old, renamed_new),
        (
            "same-pr-url-renamed-repo-uppercase-slug",
            "https://github.com/EIEI114/AGENTMESH-PRIVATE/pull/7",
            renamed_new,
        ),
        (
            "same-pr-url-renamed-repo-dot-git-equal",
            "https://github.com/eiei114/agentmesh-private.git/pull/7",
            "https://github.com/eiei114/agentmesh.git/pull/7",
        ),
        (
            "same-pr-url-renamed-repo-dot-git-differs",
            "https://github.com/eiei114/agentmesh-private.git/pull/7",
            renamed_new,
        ),
        ("same-pr-url-null-side", None, PR_URL),
        ("same-pr-url-both-null", None, None),
        ("same-pr-url-other-host", "https://example.test/x/y/pull/7", "https://example.test/x/y/pull/7"),
    ]:
        gen.case(name, {"op": "same_pr_url", "a": a, "b": b})


def runs(gen: Generator) -> None:
    # worker_runs_completed: the payload shapes `issue runs` returns.
    for name, raw in [
        ("runs-empty-list", []),
        ("runs-empty-runs-key", {"runs": []}),
        ("runs-null-runs-key", {"runs": None}),
        ("runs-empty-object", {}),
        ("runs-non-list-payload", "completed"),
        ("runs-running-after-completed", RUNS_STILL_RUNNING),
        (
            "runs-latest-completed",
            {
                "runs": [
                    {"status": "failed", "started_at": "2026-01-10T02:00:00Z"},
                    {"status": "completed", "started_at": "2026-01-10T03:00:00Z"},
                ]
            },
        ),
        (
            "runs-latest-failed",
            {
                "runs": [
                    {"status": "completed", "started_at": "2026-01-10T03:00:00Z"},
                    {"status": "failed", "started_at": "2026-01-10T04:00:00Z"},
                ]
            },
        ),
        ("runs-items-fallback", {"items": [{"status": "completed"}]}),
        (
            "runs-created-at-fallback",
            {
                "runs": [
                    {"status": "failed", "created_at": "2026-01-10T02:00:00Z"},
                    {"status": "completed", "created_at": "2026-01-10T03:00:00Z"},
                ]
            },
        ),
        ("runs-non-object-member", [{"status": "completed"}, 5]),
        ("runs-missing-status", [{}]),
        (
            "runs-tie-keeps-first",
            {
                "runs": [
                    {"status": "failed", "started_at": "2026-01-10T02:00:00Z"},
                    {"status": "completed", "started_at": "2026-01-10T02:00:00Z"},
                ]
            },
        ),
        ("runs-dispatched-blocks", {"runs": [{"status": "dispatched"}]}),
        ("runs-in-progress-blocks", {"runs": [{"status": "in_progress"}]}),
        ("runs-blank-started-at-falls-back", [
            {
                "status": "failed",
                "started_at": "",
                "created_at": "2026-01-10T02:00:00Z",
            },
            {
                "status": "completed",
                "started_at": "",
                "created_at": "2026-01-10T03:00:00Z",
            },
        ]),
        ("runs-status-number", [{"status": 1}]),
        ("runs-single-completed", [{"status": "completed"}]),
    ]:
        gen.case(name, {"op": "worker_runs_completed", "raw": raw})


def blockers(gen: Generator) -> None:
    # test-dispatch-stall-repair.py: the two rows every case starts from.
    gen.runs("repair-old", RUNS_COMPLETED)
    gen.blockers("blockers-completed-distinct-revision", NEW, [OLD])
    gen.runs("repair-old", RUNS_STILL_RUNNING)
    gen.blockers("blockers-running-worker-retains-lock", NEW, [OLD])
    gen.runs("repair-old", RUNS_COMPLETED)

    gen.blockers(
        "blockers-same-key-still-blocks",
        NEW,
        [with_metadata(OLD, dedupe_key=NEW["metadata"]["dedupe_key"])],
    )
    gen.blockers(
        "blockers-creation-order-ignored",
        NEW,
        [with_metadata(OLD, created_at="2026-01-12T00:00:00Z")],
    )
    for name, change in [
        ("blockers-unrelated-project", {"project_id": "other-project"}),
        ("blockers-peer-not-in-review", {"status": "todo"}),
        ("blockers-member-assignee", {"assignee_type": "member"}),
        ("blockers-different-source-pr", {"source_pr_url": PR_URL + "0"}),
        ("blockers-human-work-owner", {"work_owner": "human"}),
        ("blockers-unrelated-dedupe-key", {"dedupe_key": "blocked-recovery:repair-old"}),
    ]:
        gen.blockers(name, NEW, [with_metadata(OLD, **change)])

    for name, flag in [
        ("blockers-protected-release-allowed", "release_allowed"),
        ("blockers-protected-production-allowed", "production_allowed"),
        ("blockers-protected-human-review-required", "human_review_required"),
        ("blockers-protected-security-sensitive", "security_sensitive"),
        ("blockers-protected-string-flag", "breaking_change"),
    ]:
        value = "TRUE" if flag == "breaking_change" else True
        gen.blockers(name, NEW, [with_metadata(OLD, **{flag: value})])
    gen.blockers(
        "blockers-unprotected-false-string",
        NEW,
        [with_metadata(OLD, breaking_change="false")],
    )
    gen.blockers("blockers-waiting-on", NEW, [with_metadata(OLD, waiting_on="member")])
    gen.blockers("blockers-blocked-reason", NEW, [with_metadata(OLD, blocked_reason="waiting")])
    gen.blockers(
        "blockers-ordinary-task",
        with_metadata(NEW, task_kind="implementation"),
        [OLD],
    )

    # test_parent_waiting_for_its_repair_is_not_itself_an_active_writer
    waiter = parent_repair()
    gen.completed[SOURCE_ID] = gen.common.worker_runs_completed(RUNS_COMPLETED)
    gen.blockers("blockers-parent-waiter", waiter, [parent()])
    gen.completed[SOURCE_ID] = gen.common.worker_runs_completed(RUNS_STILL_RUNNING)
    gen.blockers("blockers-parent-waiter-not-completed", waiter, [parent()])
    gen.completed[SOURCE_ID] = gen.common.worker_runs_completed(RUNS_COMPLETED)
    for name, updates in [
        ("blockers-parent-waiter-human-owner", {"work_owner": "human"}),
        ("blockers-parent-waiter-protected", {"release_allowed": True}),
        ("blockers-parent-waiter-other-pr", {"pr_url": PR_URL + "0"}),
    ]:
        changed = parent(**updates)
        changed["metadata"]["source_issue_id"] = SOURCE_ID
        gen.blockers(name, waiter, [changed])

    # Collisions that are not exemptions, and rows that never collide.
    gen.blockers(
        "blockers-no-collision",
        NEW,
        [{"id": "unrelated", "identifier": "unrelated", "status": "todo", "metadata": {}}],
    )
    gen.blockers("blockers-same-id-skipped", NEW, [NEW])
    gen.blockers("blockers-empty-active", NEW, [])
    gen.blockers(
        "blockers-issue-member-assignee",
        with_metadata(NEW, assignee_type="member"),
        [OLD],
    )
    gen.blockers(
        "blockers-source-pr-unparseable",
        with_metadata(NEW, source_pr_url="not-a-pr-link"),
        [OLD],
    )
    gen.blockers(
        "blockers-dedupe-key-other-source",
        with_metadata(NEW, dedupe_key="managed-review-fix:another-parent:repair-new"),
        [OLD],
    )
    blocking_a = with_metadata(OLD, id="repair-a", identifier="repair-a", work_owner="human")
    blocking_b = with_metadata(OLD, id="repair-b", identifier="repair-b", work_owner="human")
    gen.blockers("blockers-two-blockers-in-order", NEW, [blocking_a, blocking_b])
    gen.blockers("blockers-exempt-then-blocker", NEW, [OLD, blocking_a])


def build(common) -> int:
    gen = Generator(common)
    signatures(gen)
    pull_urls(gen)
    runs(gen)
    blockers(gen)
    return gen.cases


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--implementation", required=True, type=Path)
    args = parser.parse_args()
    cases = build(load(args.implementation))
    print(f"wrote {cases} cases to {HERE}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
