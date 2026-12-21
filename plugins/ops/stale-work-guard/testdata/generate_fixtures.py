#!/usr/bin/env python3
"""Generate the parity fixtures from the vault's real Python implementation.

The oracle is `Scripts/stale_work_guard.py` itself, driven through the fake
sweeper harness of `Scripts/test-blocked-sweep.py` (`Fake`, `issue`, `run`,
`NOW`, the same `Sweep` and `StaleWorkGuard` objects `StaleWorkGuardTests`
uses). For every case this script

1. builds a synthetic board and fake Multica state with the harness,
2. annotates each board row with the facts the guard's CLI-bound methods return
   on that fake (`entered_at`, `restart_step`, `busy`, `open_prs`) by calling
   those very methods, and records the row's re-read (`current`),
3. writes the request as `<case>.input.json`, and
4. runs the real guard (`sweep`, or the pure method for the unit ops) and writes
   its answer as `<case>.expected.json`.

Both files are written; nothing is hand-edited. All ids are synthetic.
"""

from __future__ import annotations

import argparse
import copy
import importlib
import json
import os
import sys
import tempfile
from datetime import timedelta
from pathlib import Path
from unittest.mock import patch

TESTDATA = Path(__file__).resolve().parent


def load_vault(scripts: Path):
    sys.path[:0] = [str(scripts), str(scripts.parents[2] / "scripts")]
    test_module = importlib.import_module("test-blocked-sweep")
    return test_module, test_module.B, test_module.S, scripts.parents[2]


def write(name: str, request: dict, result) -> None:
    for suffix, value in (("input", request), ("expected", result)):
        path = TESTDATA / f"{name}.{suffix}.json"
        with path.open("w", encoding="utf-8", newline="\n") as handle:
            handle.write(json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n")
    print("wrote", name)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scripts-dir", required=True, type=Path)
    args = parser.parse_args()
    T, B, S, ROOT = load_vault(args.scripts_dir.resolve())
    NOW = T.NOW

    class QoderFake(T.Fake):
        """A project whose workflow has the `qoder_patch` step."""

        def api(self, call):
            if call[:2] == ["workflow", "get"]:
                return dict(id="workflow", steps=[dict(status_key="qoder_patch"), dict(status_key="todo")])
            return super().api(call)

    def days_ago(days):
        return (NOW - timedelta(days=days)).isoformat()

    def entered(fake, ref, days, to=None, naive=False):
        stamp = NOW - timedelta(days=days)
        if naive:
            stamp = stamp.replace(tzinfo=None)
        fake.timeline[ref] = [dict(action="status_changed", created_at=stamp.isoformat(),
                                   details={"from": "in_review", "to": to or fake.issues[ref]["status"]})]

    def sweep_case(name, fake, *, apply=True, stale=None, prior=None, processed=(), pending=(),
                   entered_none=(), board=None, now=NOW):
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {}, clear=True):
            store = Path(temp) / "state"
            for ref, state in (prior or {}).items():
                B.save_state(store / "sources" / (ref + ".json"), state)
            for ref in pending:
                B.save_state(store / "pending" / (ref + ".json"), {"pending": True})
            sweep = B.Sweep(ROOT, api=fake.api, github=lambda url: copy.deepcopy(fake.views[url]),
                            store=store, now=now, reserved=lambda _: False)
            sweep.agents = fake.agents
            sweep.policy = {"stale_work": stale} if stale is not None else {}
            guard = S.StaleWorkGuard(sweep)
            rows = board if board is not None else list(fake.issues.values())
            original = guard.entered_at
            guard.entered_at = lambda row: None if row["id"] in entered_none else original(row)
            annotated, states = [], {}
            for row in rows:
                note = copy.deepcopy(row)
                moment = guard.entered_at(row)
                note["entered_at"] = moment.isoformat() if moment else None
                note["restart_step"] = guard.restart_step(row)
                note["busy"] = guard.busy(row)
                note["open_prs"] = guard.pr_urls(row)
                if row["id"] in fake.issues:
                    note["current"] = copy.deepcopy(fake.issues[row["id"]])
                annotated.append(note)
                states[row["id"]] = sweep.state(row["id"])
            request = {"op": "sweep", "board": annotated, "now": now.isoformat(),
                       "sweep_policy": copy.deepcopy(sweep.policy), "states": states,
                       "processed": list(processed), "apply": apply}
            try:
                result = guard.sweep(rows, apply=apply, processed=processed)
            except Exception as exc:  # noqa: BLE001 - the whole-call failure document
                result = {"error": {"kind": "failed", "message": str(exc)}}
            write(name, request, result)

    old = days_ago(20)

    # --- sweep: the three decision branches -------------------------------------------------
    fake = T.Fake([T.issue("b1", created_at=days_ago(9))])
    entered(fake, "b1", 8)
    sweep_case("sweep-restart-blocked-week", fake)

    fake = T.Fake([T.issue("b1", created_at=days_ago(9))])
    entered(fake, "b1", 8)
    sweep_case("sweep-restart-dry-run", fake, apply=False)

    fake = QoderFake([T.issue("q1", created_at=days_ago(9))])
    entered(fake, "q1", 8)
    sweep_case("sweep-restart-qoder-project", fake)

    fake = T.Fake([T.issue("b2", created_at=days_ago(12))])
    fake.prs["b2"] = [dict(url=T.URL, state="OPEN"), dict(url=T.URL + "0", state="MERGED"),
                      dict(url=T.URL + "1", state="open")]
    entered(fake, "b2", 3.5)
    sweep_case("sweep-close-after-restart", fake,
               prior={"b2": {"stale_restart": {"at": days_ago(5)},
                             "native_cycles": {"e": {"status": "assessing", "dispatches": []}}}})

    fake = T.Fake([T.issue("t1", status="todo", created_at=old), T.issue("r1", status="in_review", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    fake.prs["t1"] = [dict(url=T.URL, state="OPEN")]
    sweep_case("sweep-close-at-cap", fake)

    fake = T.Fake([T.issue("b3", created_at=days_ago(12))])
    entered(fake, "b3", 5)
    sweep_case("sweep-blocked-5d-no-action", fake)

    # --- sweep: skips -------------------------------------------------------------------------
    fake = T.Fake([T.issue("h1", status="todo", created_at=old, assignee_type="member"),
                   T.issue("w1", status="todo", created_at=old, metadata={"work_owner": "Human"}),
                   T.issue("w2", status="todo", created_at=old, metadata={"work_owner": "OWNER"}),
                   T.issue("m1", status="started_4", created_at=old),
                   T.issue("y1", status="todo", created_at=old),
                   T.issue("n1", status="todo")])
    for ref in fake.issues:
        entered(fake, ref, 11)
    entered(fake, "y1", 2)
    sweep_case("sweep-human-owned-skip", fake)

    fake = T.Fake([T.issue("young", status="todo", created_at=days_ago(2)),
                   T.issue("badtime", status="todo", created_at="not-a-time"),
                   T.issue("old", status="todo", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    sweep_case("sweep-young-and-unparsable-created", fake)

    # --- sweep: busy deferral (each reason) ---------------------------------------------------
    fake = T.Fake([T.issue("a0", status="todo", created_at=old), T.issue("a1", status="todo", created_at=old),
                   T.issue("a2", status="todo", created_at=old), T.issue("a3", status="todo", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    fake.runs["a0"] = [T.run("live", status="running", error=None)]
    fake.wakeups["a1"] = [dict(status="armed")]
    sweep_case("sweep-busy-run-wakeup-pending", fake, pending=("a2",))

    # --- sweep: age unknown -------------------------------------------------------------------
    fake = T.Fake([T.issue("u1", status="todo", created_at=old), T.issue("u2", status="todo", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    sweep_case("sweep-age-unknown", fake, entered_none=("u1",))

    # --- sweep: per-tick cap ------------------------------------------------------------------
    fake = T.Fake([T.issue("a%d" % n, status="todo", created_at=days_ago(30 - n)) for n in range(8)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    fake.runs["a0"] = [T.run("live", status="running", error=None)]
    sweep_case("sweep-per-tick-cap", fake)
    sweep_case("sweep-per-tick-cap-dry-run", fake, apply=False)
    sweep_case("sweep-per-tick-cap-custom", fake, stale={"max_actions_per_tick": 2})

    # --- sweep: processed, policy, disabled, changed before write -----------------------------
    fake = T.Fake([T.issue("p1", status="todo", created_at=old), T.issue("p2", status="todo", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11)
    sweep_case("sweep-processed-skip", fake, processed=("p1",))
    sweep_case("sweep-disabled", fake, stale={"enabled": False})
    sweep_case("sweep-custom-steps-and-days", fake,
               stale={"steps": ["todo"], "close_days": 11.5, "restart_blocked_days": 2.5,
                      "close_after_restart_days": 1})

    fake = T.Fake([T.issue("c1", created_at=days_ago(9)), T.issue("c2", status="todo", created_at=old),
                   T.issue("c3", status="todo", created_at=old)])
    for ref in fake.issues:
        entered(fake, ref, 11 if ref != "c1" else 8, to="blocked" if ref == "c1" else "todo")
    snapshot = copy.deepcopy(list(fake.issues.values()))
    fake.issues["c1"]["status"] = "todo"
    fake.issues["c2"]["assignee_type"] = "member"
    sweep_case("sweep-source-changed-before-write", fake, board=snapshot)

    # --- sweep: naive / aware datetimes -------------------------------------------------------
    fake = T.Fake([T.issue("n1", status="todo", created_at=old), T.issue("n2", status="todo", created_at=old)])
    entered(fake, "n1", 11, naive=True)
    entered(fake, "n2", 11)
    sweep_case("sweep-naive-entered-at-is-a-row-error", fake)

    fake = T.Fake([T.issue("n3", status="todo", created_at=(NOW - timedelta(days=20)).replace(tzinfo=None).isoformat())])
    entered(fake, "n3", 11)
    sweep_case("sweep-naive-created-at-fails-the-call", fake)

    # --- unit ops, called on the real guard ---------------------------------------------------
    with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, {}, clear=True):
        unit_fake = T.Fake()
        sweep = B.Sweep(ROOT, api=unit_fake.api, github=lambda url: {}, store=Path(temp) / "state",
                        now=NOW, reserved=lambda _: False)
        sweep.agents = unit_fake.agents

        def guard_with(stale=None):
            sweep.policy = {"stale_work": stale} if stale is not None else {}
            return S.StaleWorkGuard(sweep)

        for name, value in (("zulu", "2026-11-17T04:00:00Z"), ("offset", "2026-11-17T13:00:00+09:00"),
                            ("naive-date", "2026-11-17"), ("fraction", "2026-11-17T04:00:00.123456Z"),
                            ("empty", ""), ("null", None), ("garbage", "yesterday")):
            parsed = S.parse(value)
            write("parse-" + name, {"op": "parse", "value": value}, parsed.isoformat() if parsed else None)

        for name, stale in (("default", None), ("override", {"close_days": 4, "steps": ["todo"]}),
                            ("empty-section", {})):
            write("policy-of-" + name, {"op": "policy_of", "sweep_policy": {"stale_work": stale} if stale is not None else {}},
                  S.policy_of({"stale_work": stale} if stale is not None else {}))
        write("policy-of-null-section", {"op": "policy_of", "sweep_policy": {"stale_work": None}},
              S.policy_of({"stale_work": None}))

        for name, row in (("member", dict(assignee_type="member")),
                          ("owner-uppercase", dict(assignee_type="agent", metadata={"work_owner": "Owner"})),
                          ("packed-metadata", dict(assignee_type="agent", metadata='{"work_owner": "human"}')),
                          ("ai", dict(assignee_type="agent", metadata={"work_owner": "ai"})),
                          ("no-metadata", dict(assignee_type="agent"))):
            write("human-owned-" + name, {"op": "human_owned", "issue": row}, S.human_owned(row))

        board = [T.issue("k1", status="todo", created_at=days_ago(11)), T.issue("k2", status="blocked", created_at=days_ago(30)),
                 T.issue("k3", status="done", created_at=days_ago(30)), T.issue("k4", status="todo", created_at=days_ago(1)),
                 T.issue("k5", status="todo", created_at=days_ago(11), assignee_type="member"),
                 T.issue("k6", status="in_review", created_at=days_ago(3))]
        guard = guard_with()
        write("candidates-mixed-board", {"op": "candidates", "board": board, "now": NOW.isoformat(), "sweep_policy": {}},
              guard.candidates(board))
        guard = guard_with({"restart_blocked_days": 1})
        write("candidates-floor-one-day", {"op": "candidates", "board": board, "now": NOW.isoformat(),
                                           "sweep_policy": {"stale_work": {"restart_blocked_days": 1}}},
              guard.candidates(board))

        def decide_case(name, status, days, state=None, stale=None):
            guard = guard_with(stale)
            entered_at = NOW - timedelta(days=days)
            action, reason, age = guard.decide({"status": status}, entered_at, state or {})
            write("decide-" + name,
                  {"op": "decide", "issue": {"status": status}, "now": NOW.isoformat(), "entered": entered_at.isoformat(),
                   "state": state or {}, "sweep_policy": {"stale_work": stale} if stale is not None else {}},
                  [action, reason, age])

        decide_case("blocked-restart", "blocked", 7.4)
        decide_case("blocked-below-restart", "blocked", 6.9)
        decide_case("blocked-close-after-restart", "blocked", 3.2, {"stale_restart": {"at": days_ago(5)}})
        decide_case("blocked-after-restart-too-young", "blocked", 2.9, {"stale_restart": {"at": days_ago(5)}})
        decide_case("todo-close-at-cap", "todo", 10.75)
        decide_case("todo-young", "in_review", 9.99)
        decide_case("blocked-close-days-without-restart-branch", "blocked", 7, {"stale_restart": {}})
        decide_case("custom-days", "started_2", 4.5, stale={"close_days": 4})

        for name, status, action, reason, age, prs, dest in (
                ("restart-todo", "blocked", "restart", "blocked_8d_first_restart", 8.04, [], "todo"),
                ("restart-qoder", "blocked", "restart", "blocked_8d_first_restart", 8.04, [], "qoder_patch"),
                ("close-with-prs", "todo", "close", "todo_11d", 11.26, [T.URL, T.URL + "7"], "cancelled"),
                ("close-without-prs", "blocked", "close", "blocked_again_after_stale_restart", 3.5, [], "cancelled"),
                ("label-in-review", "in_review", "close", "in_review_12d", 12.0, [], "cancelled"),
                ("label-qoder-patch", "qoder_patch", "close", "qoder_patch_10d", 10.05, [], "cancelled"),
                ("label-started-2", "started_2", "close", "started_2_10d", 10.95, [], "cancelled"),
                ("label-started-3", "started_3", "close", "started_3_10d", 10.0, [], "cancelled"),
                ("label-unmapped", "backlog", "close", "backlog_10d", 10.0, [], "cancelled")):
            guard = guard_with()
            text = guard.comment({"status": status}, action, reason, age, prs, dest)
            write("comment-" + name,
                  {"op": "comment", "issue": {"status": status}, "action": action, "reason": reason, "age": age,
                   "prs": prs, "dest": dest, "sweep_policy": {}}, text)
        guard = guard_with({"close_after_restart_days": 5})
        write("comment-restart-custom-days",
              {"op": "comment", "issue": {"status": "blocked"}, "action": "restart", "reason": "r", "age": 7.0,
               "sweep_policy": {"stale_work": {"close_after_restart_days": 5}}},
              guard.comment({"status": "blocked"}, "restart", "r", 7.0, []))

        guard = guard_with()
        stale_meta = {k: "x" for k in S.STALE_NOTE_KEYS[:3]} | {"keep": "y"}
        for name, row, action, dest in (
                ("restart-with-notes", dict(id="i1", metadata=stale_meta), "restart", "todo"),
                ("restart-no-notes", dict(id="i1", metadata={"keep": "y"}), "restart", "qoder_patch"),
                ("close", dict(id="i1", metadata=stale_meta), "close", "cancelled")):
            text = guard.comment({"status": "blocked"}, action, "reason", 8.0, [], dest)
            write("plan-commands-" + name,
                  {"op": "plan_commands", "issue": row, "action": action, "text": text, "dest": dest,
                   "now": NOW.isoformat()},
                  guard.plan_commands(row, action, text, dest))

        for name, state in (("assessing", {"native_cycles": {"a": {"status": "assessing"}, "b": {"status": "done"}}, "keep": 1}),
                            ("no-cycles", {"attempts": []})):
            write("release-reservations-" + name, {"op": "release_reservations", "state": copy.deepcopy(state)},
                  guard.release_reservations(copy.deepcopy(state)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
