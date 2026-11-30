"""Write the synthetic request fixtures for the stalled work port.

The requests are hand-authored and synthetic: no real issue IDs, run IDs,
people, vault paths or live Multica data appear in them. Run this before
`generate_expected.py`, which fills in the Python output for each request.

Usage:
    python -B plugins/ops/audit-stalled-work/testdata/generate_inputs.py
"""

import json
from pathlib import Path

OUT = Path(__file__).parent

ISSUE = {
    "id": "i-1",
    "identifier": "DOT-1",
    "title": "t",
    "status": "todo",
    "assignee_id": "agent-a",
}
NO_ASSIGNEE = {"id": "i-2", "identifier": "DOT-2", "title": "t", "status": "in_progress"}

CASES = {}

CASES["no-run"] = dict(issue=ISSUE, runs=[], reason="in_progress_without_runs")
CASES["no-run-without-assignee"] = dict(
    issue=NO_ASSIGNEE, runs=[], reason="in_progress_without_runs"
)
CASES["latest-run-started-at"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "failed", "started_at": "2026-11-18T01:00:00Z"},
        {"id": "r-2", "status": "completed", "started_at": "2026-11-18T03:00:00Z"},
        {"id": "r-3", "status": "queued", "started_at": "2026-11-18T02:00:00Z"},
    ],
    reason="todo_has_queued_run",
)
CASES["latest-run-created-at-fallback"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "queued", "created_at": "2026-11-18T01:00:00Z"},
        {"id": "r-2", "status": "running", "created_at": "2026-11-18T04:00:00Z"},
    ],
    reason="todo_has_running_run",
)
CASES["latest-run-first-wins-tie"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "running", "started_at": "2026-11-18T05:00:00Z"},
        {"id": "r-2", "status": "completed", "started_at": "2026-11-18T05:00:00Z"},
    ],
    reason="todo_has_running_run",
)
CASES["latest-run-started-at-wins-over-created-at"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "completed",
            "started_at": "2026-11-18T01:00:00Z",
            "created_at": "2026-11-18T09:00:00Z",
        },
        {
            "id": "r-2",
            "status": "failed",
            "started_at": "2026-11-18T02:00:00Z",
            "created_at": "2026-11-18T02:00:00Z",
        },
    ],
    reason="todo_assigned_latest_run_terminal",
)
CASES["latest-run-empty-key-is-lowest"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "queued"},
        {"id": "r-2", "status": "running", "started_at": "2026-11-18T02:00:00Z"},
    ],
    reason="todo_has_running_run",
)
CASES["latest-run-null-created-at"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "running",
            "started_at": "2025-01-01T00:00:00Z",
        },
        {"id": "r-2", "status": "failed", "created_at": None},
    ],
    reason="todo_has_running_run",
)
CASES["excerpt-stdout-stderr"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "completed",
            "result": {
                "output": "  first line\r\n\r\n   second line  \nthird  ",
                "stderr": "  warn one\r\nwarn two  ",
            },
        }
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-empty-output"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": "", "stderr": ""}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-whitespace-only-output"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "completed",
            "result": {"output": " \n\n\t", "stderr": "\r\n"},
        }
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-falsy-scalars"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": 0, "stderr": False}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-scalar-values"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": 1.5, "stderr": True}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-result-not-object"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": "plain text result"}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-line-boundaries"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "completed",
            "result": {"output": "a\u2028b\x0b\x0cc\x85d\x1f e\r\re"},
        }
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-limit-240-exact"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": "a" * 240}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-limit-241-truncated"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": "b" * 241}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-astral-unicode-boundary"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "completed", "result": {"output": "\U0001f600" * 241}}
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["excerpt-custom-limit"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {"output": "0123456789ab"}}],
    reason="in_progress_latest_run_completed_no_status_transition",
    limit=10,
)
CASES["reason-in-progress-without-assignee"] = dict(
    issue=NO_ASSIGNEE, runs=[], reason="in_progress_without_assignee"
)
CASES["reason-failed-run-with-error"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "failed", "error": "  boom: provider 500  "}],
    reason="in_progress_latest_run_failed",
)
CASES["reason-failed-run-without-error"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "error", "error": "   "}],
    reason="in_progress_latest_run_failed",
)
CASES["reason-completed-with-output"] = dict(
    issue=ISSUE,
    runs=[
        {"id": "r-1", "status": "completed", "result": {"output": "wrote the PR body"}}
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["reason-completed-empty-output"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "result": {}}],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["reason-cursor-bridge-terminated"] = dict(
    issue=ISSUE,
    runs=[
        {
            "id": "r-1",
            "status": "completed",
            "result": {
                "output": "Cursor bridge terminated with exit code 1",
                "stderr": "no handoff",
            },
        }
    ],
    reason="in_progress_latest_run_completed_no_status_transition",
)
CASES["reason-cancelled-run"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "cancelled", "result": {"output": "cancel requested"}}],
    reason="in_progress_latest_run_cancelled",
)
CASES["reason-todo-has-running-run"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "running", "started_at": "2026-11-18T06:00:00Z"}],
    reason="todo_has_running_run",
)
CASES["reason-todo-hung-tool-use"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "running", "started_at": "2026-11-18T06:00:00Z"}],
    reason="todo_running_run_hung_tool_use",
)
CASES["reason-todo-has-queued-run"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "queued", "created_at": "2026-11-18T06:00:00Z"}],
    reason="todo_has_queued_run",
)
CASES["reason-todo-assigned-latest-run-terminal"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "completed", "started_at": "2026-11-18T06:00:00Z"}],
    reason="todo_assigned_latest_run_terminal",
)
CASES["reason-todo-assigned-but-idle"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "failed", "started_at": "2026-11-01T06:00:00Z"}],
    reason="todo_assigned_but_idle",
)
CASES["reason-unclassified"] = dict(
    issue=ISSUE,
    runs=[{"id": "r-1", "status": "running"}],
    reason="something_else",
)


def main() -> None:
    for name, request in CASES.items():
        path = OUT / f"{name}.input.json"
        path.write_text(
            json.dumps(request, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
            newline="\n",
        )
    print(len(CASES))


if __name__ == "__main__":
    main()
