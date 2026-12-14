#!/usr/bin/env python3
"""Regenerate this crate's parity fixtures from the vault's Python module.

Every `*.expected.json` file is the Python implementation's own return value for
the matching `*.input.json` request. Nothing here is written by hand.

Usage, from the crate directory:

```sh
python testdata/regenerate.py --implementation "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/autopilot_common.py"
```

The script imports `autopilot_common.py` by path with `importlib`, so no
controller, Multica call, git command or release step runs. It changes into this
`testdata/` directory before generating, because the Python implementation opens
the session JSONL by path and the expected `session_file` value has to be the
same synthetic relative name the port receives.

The watchdog cases pin the clock: Python's `observe_autopilot_failure` reads the
system clock inside `autopilot_heartbeat.utc_now`, so this generator replaces
that function with a fixed timestamp for exactly those calls. The port takes the
same instant as its `now` request field.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPTS = Path(__file__).resolve().parent

STDERR_EXTENSION_LOAD = (
    "Extension path does not exist: synthetic/extensions/agent-bundle-loader.ts\n"
    "Unknown option: --agent-bundle\n"
)
STDERR_PROVIDER_AUTH = "HTTP 401 Unauthorized: invalid API key for provider authentication\n"
STDERR_PROVIDER_CAPACITY = "HTTP 429 Too Many Requests: provider quota exceeded for model lane\n"
STDERR_RUNTIME_OFFLINE = (
    "daemon offline: could not connect to the daemon; no runtimes online\n"
)
STDERR_WATCHDOG_IDLE = (
    "idle watchdog terminated run after assigned-but-idle threshold\n"
    'MULTICA_HEARTBEAT {"controller":"fixture-controller","detail":"synthetic phase start",'
    '"event":"phase_start","phase":"fixture_collect","ts":"2026-07-12T00:00:00Z"}\n'
)
STDERR_EXIT_STATUS_1 = "pi exited with error: exit status 1\n"
STDERR_EMPTY = "\n"

SESSION_INIT_ONLY = "session-init-only.jsonl"
SESSION_WITH_PROGRESS = "session-with-progress.jsonl"
SESSION_MALFORMED = "session-malformed.jsonl"
SESSION_MISSING = "synthetic-missing-session.jsonl"

ISSUE_KEY = "FIX-842"
PROJECT_KEY = "fixture-project"
EVENT_TS = "2026-07-12T00:00:00+09:00"
WATCHDOG_NOW = "2026-07-12T01:00:00Z"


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

    # -- request dispatch -------------------------------------------------
    def compute(self, request: dict):
        op = request["op"]
        if op == "summarize_stderr":
            return self.common.summarize_stderr(
                request["text"], limit=request.get("limit", 240)
            )
        if op == "extract_exit_code":
            return self.common.extract_exit_code(
                *request["texts"], explicit=request.get("explicit")
            )
        if op == "message_has_progress":
            return self.common._message_has_progress(request["message"])
        if op == "analyze_session_progress":
            return self.common.analyze_session_progress(request.get("session_path"))
        if op == "issue_blocked_evidence":
            return self.common.issue_blocked_evidence(
                request.get("issue"), request.get("evidence_text", "")
            )
        if op == "classify_failure_code":
            return self.common.classify_failure_code(
                request.get("evidence_text", ""),
                issue=request.get("issue"),
                session_progress=request.get("session_progress"),
            )
        if op == "run_failure_evidence":
            return list(self.common.run_failure_evidence(request.get("run")))
        if op == "observe_autopilot_failure":
            return self.observe(request).to_dict()
        if op == "build_failure_feedback_event":
            observation = self.to_observation(request["observation"])
            return self.common.build_failure_feedback_event(
                observation,
                controller=request["controller"],
                project_key=request.get("project_key", "workspace"),
                run_source=request.get("run_source", "autopilot"),
                issue_key=request.get("issue_key"),
                ts=request["ts"],
            )
        raise SystemExit(f"unknown op {op!r}")

    def observe(self, request: dict):
        import autopilot_heartbeat

        heartbeats = None
        if request.get("heartbeat_lines") is not None:
            lines = request["heartbeat_lines"]
            if isinstance(lines, str):
                text = lines
            else:
                text = "\n".join(lines)
            heartbeats = autopilot_heartbeat.parse_heartbeat_lines(text)
        with pinned_clock(autopilot_heartbeat, request.get("now")):
            return self.common.observe_autopilot_failure(
                request.get("run"),
                issue=request.get("issue"),
                stderr=request.get("stderr"),
                exit_code=request.get("exit_code"),
                session_path=request.get("session_path"),
                run_messages=request.get("run_messages"),
                heartbeats=heartbeats,
            )

    def to_observation(self, payload: dict):
        observation = self.common.FailureObservation(
            failure_code=payload["failure_code"],
            exit_code=payload.get("exit_code"),
            stderr_summary=payload.get("stderr_summary", ""),
            model_provider=payload.get("model_provider"),
            model_name=payload.get("model_name"),
            runtime_id=payload.get("runtime_id"),
            run_id=payload.get("run_id"),
            task_id=payload.get("task_id"),
            agent_id=payload.get("agent_id"),
            session_path=payload.get("session_path"),
            session_progress=payload.get("session_progress") or {},
            run_status=payload.get("run_status"),
            watchdog_detail=payload.get("watchdog_detail") or {},
        )
        return observation

    # -- writing ----------------------------------------------------------
    def case(self, name: str, request: dict) -> None:
        expected = self.compute(request)
        write(name, request, expected)
        self.cases += 1


@contextmanager
def pinned_clock(module, value):
    if value is None:
        yield
        return
    fixed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    original = module.utc_now
    module.utc_now = lambda: fixed
    try:
        yield
    finally:
        module.utc_now = original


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


def session_text(name: str) -> str:
    return (HERE / name).read_text(encoding="utf-8")


def build(common) -> int:
    gen = Generator(common)

    # test_summarize_stderr_collapses_and_truncates
    gen.case(
        "summarize-collapses-and-truncates",
        {"op": "summarize_stderr", "text": "line one\n\nline two\n", "limit": 20},
    )
    gen.case(
        "summarize-truncates-long",
        {"op": "summarize_stderr", "text": "x" * 300},
    )
    gen.case("summarize-empty", {"op": "summarize_stderr", "text": ""})
    gen.case(
        "summarize-collapses-carriage-returns",
        {"op": "summarize_stderr", "text": "  alpha \r\n\r\n beta\r\n", "limit": 240},
    )
    gen.case(
        "summarize-keeps-limit-boundary",
        {"op": "summarize_stderr", "text": "x" * 241, "limit": 241},
    )

    # test_extract_exit_code_from_common_shapes
    gen.case(
        "extract-exit-status",
        {"op": "extract_exit_code", "texts": ["pi exited with error: exit status 1"]},
    )
    gen.case(
        "extract-exit-terminated-paren",
        {"op": "extract_exit_code", "texts": ["bridge terminated (exit 1)"]},
    )
    gen.case("extract-exit-none", {"op": "extract_exit_code", "texts": [""]})
    gen.case("extract-exit-explicit", {"op": "extract_exit_code", "texts": [], "explicit": 2})
    gen.case(
        "extract-exit-explicit-unparsable",
        {"op": "extract_exit_code", "texts": ["exited with code 7"], "explicit": "two"},
    )
    gen.case(
        "extract-exit-pattern-order",
        {"op": "extract_exit_code", "texts": ["exit code 9 then exit status 5"]},
    )
    gen.case(
        "extract-exit-second-text",
        {"op": "extract_exit_code", "texts": ["nothing to see", "exit code 9"]},
    )

    # message progress rules
    gen.case(
        "message-progress-user-text",
        {"op": "message_has_progress", "message": {"role": "user", "content": "hello"}},
    )
    gen.case(
        "message-progress-blank-user-text",
        {"op": "message_has_progress", "message": {"role": "user", "content": "   "}},
    )
    gen.case(
        "message-progress-assistant-usage",
        {
            "op": "message_has_progress",
            "message": {"role": "assistant", "usage": {"totalTokens": 1}, "content": ""},
        },
    )
    gen.case(
        "message-progress-assistant-snake-tool-calls",
        {
            "op": "message_has_progress",
            "message": {"role": "assistant", "tool_calls": [{"name": "read"}], "content": ""},
        },
    )
    gen.case(
        "message-progress-tool-result",
        {"op": "message_has_progress", "message": {"role": "toolResult", "content": ""}},
    )
    gen.case(
        "message-progress-system-role",
        {"op": "message_has_progress", "message": {"role": "system", "content": "ignored"}},
    )

    # test_analyze_session_progress_init_only_and_progress
    gen.case(
        "analyze-session-init-only",
        {
            "op": "analyze_session_progress",
            "session_path": SESSION_INIT_ONLY,
            "session_text": session_text(SESSION_INIT_ONLY),
        },
    )
    gen.case(
        "analyze-session-with-progress",
        {
            "op": "analyze_session_progress",
            "session_path": SESSION_WITH_PROGRESS,
            "session_text": session_text(SESSION_WITH_PROGRESS),
        },
    )
    gen.case(
        "analyze-session-malformed-lines",
        {
            "op": "analyze_session_progress",
            "session_path": SESSION_MALFORMED,
            "session_text": session_text(SESSION_MALFORMED),
        },
    )
    gen.case(
        "analyze-session-missing-file",
        {"op": "analyze_session_progress", "session_path": SESSION_MISSING},
    )
    gen.case("analyze-session-no-path", {"op": "analyze_session_progress"})

    # the five test_classify_* cases
    gen.case(
        "classify-provider-capacity",
        {"op": "classify_failure_code", "evidence_text": STDERR_PROVIDER_CAPACITY},
    )
    gen.case(
        "classify-provider-auth",
        {"op": "classify_failure_code", "evidence_text": STDERR_PROVIDER_AUTH},
    )
    gen.case(
        "classify-extension-load",
        {"op": "classify_failure_code", "evidence_text": STDERR_EXTENSION_LOAD},
    )
    gen.case(
        "classify-runtime-offline",
        {"op": "classify_failure_code", "evidence_text": STDERR_RUNTIME_OFFLINE},
    )
    gen.case(
        "classify-watchdog-idle",
        {"op": "classify_failure_code", "evidence_text": STDERR_WATCHDOG_IDLE},
    )

    # test_classify_issue_blocked_from_issue_status
    gen.case(
        "classify-issue-blocked-from-issue-status",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "issue": {
                "status": "blocked",
                "title": "Synthetic blocked issue",
                "description": "synthetic body",
            },
        },
    )
    # the block evidence branches the Python tests do not reach
    gen.case(
        "classify-issue-blocked-from-waiting-on-metadata",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "issue": {"status": "todo", "metadata": {"waiting_on": "member"}},
        },
    )
    gen.case(
        "classify-issue-blocked-from-title-hint",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "issue": {
                "status": "todo",
                "title": "Pending approval for the synthetic release",
                "description": "synthetic body",
            },
        },
    )
    gen.case(
        "classify-issue-blocked-from-body-frontmatter",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "issue": {
                "status": "todo",
                "title": "Synthetic issue",
                "description": "---\ntitle: x\n---\nNeeds decision before the synthetic lane starts.",
            },
        },
    )
    gen.case(
        "classify-issue-blocked-from-evidence-pattern",
        {"op": "classify_failure_code", "evidence_text": "preflight_failed: synthetic gate"},
    )
    gen.case(
        "issue-blocked-evidence-empty",
        {"op": "issue_blocked_evidence", "evidence_text": ""},
    )
    gen.case(
        "issue-blocked-evidence-word-boundary",
        {"op": "issue_blocked_evidence", "evidence_text": "unblocked already"},
    )

    # non-ASCII evidence: the matcher walks characters, so a multi-byte
    # neighbour must classify the same way Python's `re` does.
    gen.case(
        "classify-non-ascii-unknown",
        {"op": "classify_failure_code", "evidence_text": "watchdog 失敗"},
    )
    gen.case(
        "classify-non-ascii-watchdog-any-star",
        {
            "op": "classify_failure_code",
            "evidence_text": "watchdog が terminated した\n拡張の読み込みで停止",
        },
    )
    gen.case(
        "classify-non-ascii-extension-space-star",
        {
            "op": "classify_failure_code",
            "evidence_text": "unknown option:\u3000--agent-bundle（合成）",
        },
    )
    gen.case(
        "classify-non-ascii-blocked-word-boundary",
        {"op": "classify_failure_code", "evidence_text": "未処理: blocked（人間確認）"},
    )
    gen.case(
        "issue-blocked-evidence-non-ascii",
        {
            "op": "issue_blocked_evidence",
            "evidence_text": "停止中… 人間確認待ち → 再開できません",
        },
    )
    gen.case(
        "classify-issue-blocked-from-non-ascii-title-hint",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "issue": {
                "status": "todo",
                "title": "合成の承認待ち",
                "description": "synthetic body",
            },
        },
    )
    gen.case(
        "summarize-truncates-non-ascii",
        {
            "op": "summarize_stderr",
            "text": "エラーが発生しました\n\n詳細: 認証に失敗しました\n",
            "limit": 10,
        },
    )
    gen.case(
        "observe-non-ascii-stderr",
        {
            "op": "observe_autopilot_failure",
            "run": {
                "id": "run-8",
                "status": "failed",
                "error": "idle watchdog 失敗 → assigned but idle で終了",
            },
            "now": WATCHDOG_NOW,
        },
    )

    # order contract, one case per boundary
    gen.case(
        "classify-order-issue-blocked-first",
        {
            "op": "classify_failure_code",
            "evidence_text": STDERR_WATCHDOG_IDLE,
            "issue": {"status": "blocked"},
        },
    )
    gen.case(
        "classify-order-watchdog-before-runtime",
        {
            "op": "classify_failure_code",
            "evidence_text": f"{STDERR_WATCHDOG_IDLE}{STDERR_RUNTIME_OFFLINE}",
        },
    )
    gen.case(
        "classify-order-runtime-before-extension",
        {
            "op": "classify_failure_code",
            "evidence_text": f"{STDERR_RUNTIME_OFFLINE}{STDERR_EXTENSION_LOAD}",
        },
    )
    gen.case(
        "classify-order-extension-before-auth",
        {
            "op": "classify_failure_code",
            "evidence_text": f"{STDERR_EXTENSION_LOAD}{STDERR_PROVIDER_AUTH}",
        },
    )
    gen.case(
        "classify-order-auth-before-capacity",
        {
            "op": "classify_failure_code",
            "evidence_text": f"{STDERR_PROVIDER_AUTH}{STDERR_PROVIDER_CAPACITY}",
        },
    )
    gen.case(
        "classify-init-only-branch",
        {
            "op": "classify_failure_code",
            "evidence_text": "",
            "session_progress": {"init_only": True},
        },
    )
    gen.case(
        "classify-init-only-with-extension-evidence",
        {
            "op": "classify_failure_code",
            "evidence_text": STDERR_EXTENSION_LOAD,
            "session_progress": {"init_only": True},
        },
    )
    gen.case(
        "classify-unknown-for-empty-evidence",
        {"op": "classify_failure_code", "evidence_text": ""},
    )

    # test_classify_pi_boot_from_init_only_session
    gen.case(
        "observe-pi-boot-from-init-only-session",
        {
            "op": "observe_autopilot_failure",
            "run": {
                "id": "run-1",
                "status": "failed",
                "runtime_id": "runtime-1",
                "agent_id": "agent-1",
                "error": STDERR_EXIT_STATUS_1,
            },
            "session_path": SESSION_INIT_ONLY,
            "session_text": session_text(SESSION_INIT_ONLY),
        },
    )
    # test_classify_unknown_for_empty_stderr_without_session
    gen.case(
        "observe-unknown-for-empty-stderr-without-session",
        {
            "op": "observe_autopilot_failure",
            "run": {"id": "run-2", "status": "failed", "error": ""},
            "stderr": STDERR_EMPTY,
        },
    )
    # test_malformed_stderr_still_classifies_with_session_evidence
    gen.case(
        "observe-malformed-stderr-still-classifies",
        {
            "op": "observe_autopilot_failure",
            "run": {"id": "run-4", "status": "failed", "error": "!!! not json !!!"},
            "stderr": "{broken",
            "session_path": SESSION_INIT_ONLY,
            "session_text": session_text(SESSION_INIT_ONLY),
        },
    )
    # test_build_failure_feedback_event_is_compact
    extension_observation = gen.compute(
        {
            "op": "observe_autopilot_failure",
            "run": {
                "id": "run-3",
                "status": "failed",
                "runtime_id": "runtime-3",
                "error": STDERR_EXTENSION_LOAD,
            },
            "session_path": SESSION_INIT_ONLY,
            "session_text": session_text(SESSION_INIT_ONLY),
        }
    )
    gen.case(
        "observe-extension-load-with-session",
        {
            "op": "observe_autopilot_failure",
            "run": {
                "id": "run-3",
                "status": "failed",
                "runtime_id": "runtime-3",
                "error": STDERR_EXTENSION_LOAD,
            },
            "session_path": SESSION_INIT_ONLY,
            "session_text": session_text(SESSION_INIT_ONLY),
        },
    )
    gen.case(
        "build-failure-feedback-event-is-compact",
        {
            "op": "build_failure_feedback_event",
            "observation": extension_observation,
            "controller": "todo-runner",
            "project_key": PROJECT_KEY,
            "issue_key": ISSUE_KEY,
            "ts": EVENT_TS,
        },
    )
    gen.case(
        "build-failure-feedback-event-defaults",
        {
            "op": "build_failure_feedback_event",
            "observation": {
                "failure_code": "unknown_failure",
                "exit_code": None,
                "stderr_summary": "",
            },
            "controller": "repair-sentinel",
            "ts": EVENT_TS,
        },
    )

    # watchdog detail: the branch that needs the pinned clock
    watchdog_request = {
        "op": "observe_autopilot_failure",
        "run": {"id": "run-5", "status": "failed", "runtime_id": "runtime-5"},
        "stderr": STDERR_WATCHDOG_IDLE,
        "session_path": SESSION_INIT_ONLY,
        "session_text": session_text(SESSION_INIT_ONLY),
        "now": WATCHDOG_NOW,
    }
    gen.case("observe-watchdog-detail", watchdog_request)
    gen.case(
        "build-failure-feedback-event-watchdog-note",
        {
            "op": "build_failure_feedback_event",
            "observation": gen.compute(watchdog_request),
            "controller": "todo-runner",
            "project_key": PROJECT_KEY,
            "issue_key": ISSUE_KEY,
            "ts": EVENT_TS,
        },
    )
    gen.case(
        "observe-watchdog-detail-from-run-stderr",
        {
            "op": "observe_autopilot_failure",
            "run": {
                "id": "run-6",
                "status": "failed",
                "result": {"stderr": STDERR_WATCHDOG_IDLE, "output": ""},
            },
            "now": WATCHDOG_NOW,
        },
    )

    # evidence collection
    gen.case(
        "run-failure-evidence-combines",
        {
            "op": "run_failure_evidence",
            "run": {
                "error": " boom ",
                "result": {"stderr": " err ", "output": " out "},
            },
        },
    )
    gen.case(
        "run-failure-evidence-stderr-falls-back-to-output",
        {"op": "run_failure_evidence", "run": {"result": {"output": " out "}}},
    )
    gen.case("run-failure-evidence-empty", {"op": "run_failure_evidence", "run": {}})
    gen.case(
        "observe-explicit-exit-code-wins",
        {
            "op": "observe_autopilot_failure",
            "run": {"id": "run-7", "status": "failed"},
            "stderr": STDERR_EXIT_STATUS_1,
            "exit_code": 42,
        },
    )
    return gen.cases


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--implementation",
        required=True,
        type=Path,
        help="path to the vault's autopilot_common.py",
    )
    args = parser.parse_args()
    common = load(args.implementation.resolve())
    import os

    os.chdir(HERE)
    cases = build(common)
    print(f"wrote {cases} parity cases to {HERE}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
