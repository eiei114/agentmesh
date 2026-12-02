"""Generate the parity pairs with the vault Python oracle, never its runner.

Usage, from the repository root:

    python plugins/ops/direct-tick-alert/testdata/generate_expected.py "$VAULT_SCRIPTS"

`$VAULT_SCRIPTS` is the vault's `4_Project/Multica-Agent-Strategy/Scripts`.
The generator imports `alert-direct-tick-health` and calls `needs_alert`,
`outage_key`, `flow_row`, `coverage_row`, `describe_gap` and `card_text`.

`flow_row` reads the flow-stall policy and the work-queue ledger. The generator
writes a synthetic policy into a throwaway root and points
`repair-flow-stall.ledger_rows` at a throwaway ledger directory, so the real
`ledger_rows` runs over the rows of each case and no policy, ledger, audit,
state file or Multica call from the vault is touched.
"""
import importlib
import json
import sys
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

SCRIPTS = Path(sys.argv[1]).resolve()
sys.path.insert(0, str(SCRIPTS))
alert = importlib.import_module("alert-direct-tick-health")
flow = importlib.import_module("repair-flow-stall")

OUT = Path(__file__).resolve().parent
NOW = datetime(2026, 11, 18, 12, 0, tzinfo=timezone.utc)
POLICY_RELATIVE = Path("4_Project/Multica-Agent-Strategy/Registry/flow-stall-repair-policy.json")
POLICY = {
    "schema_version": 1,
    "enabled": True,
    "stall_minutes": 60,
    "owner_alert_hours": 6,
    "stale_hold_hours": 6,
    "max_new_per_tick": 5,
    "max_open_jobs": 10,
    "max_attempts_per_source": 2,
    "source_cooldown_hours": 24,
    "lanes": [{"name": "Port Fixture Lane", "agent_id": "00000000-0000-0000-0000-000000000001"}],
}


def ordered(value):
    """A dict with sorted keys, the order `serde_json` renders."""
    return {key: ordered(item) for key, item in sorted(value.items())} if isinstance(value, dict) else value


def emit(name, request, expected):
    for suffix, document in (("input", request), ("expected", expected)):
        (OUT / f"{name}.{suffix}.json").write_text(
            json.dumps(document, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
        )


def ago(**delta):
    return NOW - timedelta(**delta)


def stamp(when):
    return when.isoformat()


def tick_row(**fields):
    return ordered(fields)


TMP = Path(tempfile.mkdtemp())
POLICY_PATH = TMP / POLICY_RELATIVE
POLICY_PATH.parent.mkdir(parents=True, exist_ok=True)
POLICY_PATH.write_text(json.dumps(POLICY), encoding="utf-8")
LEDGER = TMP / "work-queue-tick"
LEDGER.mkdir(parents=True, exist_ok=True)

# The real `ledger_rows()` defaults to the controller's ledger directory, so the
# default is replaced while the function itself still runs over the synthetic
# files: same month selection, same window, same sort.
real_ledger_rows = flow.ledger_rows


def ledger_rows(now, directory=None, hours=72):
    return real_ledger_rows(now, LEDGER, hours)


flow.ledger_rows = ledger_rows


def write_ledger(rows):
    """Lay the case's rows out as the tick ledger lines `ledger_rows` reads."""
    months = {}
    for row in rows:
        when = datetime.fromisoformat(row["started_at"].replace("Z", "+00:00"))
        months.setdefault(when.strftime("%Y-%m"), []).append(json.dumps(row, ensure_ascii=False))
    for path in LEDGER.glob("ticks-*.jsonl"):
        path.unlink()
    for month, lines in months.items():
        (LEDGER / f"ticks-{month}.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")


def emit_needs_alert(name, controller, verdict, failures=None):
    row = {"controller": controller, "verdict": verdict}
    if failures is not None:
        row["consecutive_failures"] = failures
    emit(name, {"operation": "needs_alert", "row": row}, alert.needs_alert(row))


for name, controller, verdict, failures in [
    ("needs-alert-stale", "work-queue", "stale", 0),
    ("needs-alert-missing", "review-sentinel", "missing", None),
    ("needs-alert-healthy", "work-queue", "healthy", 0),
    ("needs-alert-degraded", "work-queue", "degraded", 1),
    ("needs-alert-running", "work-queue", "running", 9),
    ("needs-alert-failing-below", "work-queue", "failing", 5),
    ("needs-alert-failing-at", "work-queue", "failing", 6),
    ("needs-alert-flow-at-one", "work-flow", "failing", 1),
    ("needs-alert-coverage-below", "review-coverage", "failing", 1),
    ("needs-alert-default-below", "review-sentinel", "failing", 2),
    ("needs-alert-default-at", "review-sentinel", "failing", 3),
    ("needs-alert-missing-count", "review-sentinel", "failing", None),
]:
    emit_needs_alert(name, controller, verdict, failures)

for name, row in [
    ("outage-key", {"controller": "work-flow", "last_tick": stamp(ago(hours=3))}),
    ("outage-key-no-tick", {"controller": "work-flow", "last_tick": None}),
]:
    emit(name, {"operation": "outage_key", "row": row}, alert.outage_key(row))


def emit_flow_row(name, rows, native_seen=None):
    write_ledger(rows)
    expected = alert.flow_row(NOW, TMP, native_seen)
    selected = real_ledger_rows(NOW, LEDGER)
    emit(
        name,
        {
            "operation": "flow_row",
            "now": stamp(NOW),
            "policy": POLICY,
            "ledger_rows": [
                {**{key: value for key, value in row.items() if key != "_at"}, "_at": row["_at"].isoformat()}
                for row in selected
            ],
            "native_seen": stamp(native_seen) if native_seen else None,
        },
        expected,
    )


def work(hours=0, minutes=0):
    return {"started_at": stamp(ago(hours=hours, minutes=minutes)), "todo_started": True}


emit_flow_row("flow-no-ledger", [])
emit_flow_row("flow-healthy", [work(hours=1)])
emit_flow_row("flow-degraded", [work(hours=3)])
emit_flow_row("flow-failing", [work(hours=7)])
emit_flow_row(
    "flow-fanout-dispatch",
    [{"started_at": stamp(ago(hours=2)), "parallel_work": {"dispatched": True}}],
)
emit_flow_row(
    "flow-no-work-rows",
    [
        {"started_at": stamp(ago(hours=5)), "todo_started": False},
        {"started_at": stamp(ago(hours=2)), "parallel_work": {"dispatched": False}},
    ],
)
# An older native observation would extend the stall, so it is ignored.
emit_flow_row("flow-native-older-ignored", [work(hours=9)], ago(hours=12))
# A newer one overrides the minutes and the verdict.
emit_flow_row("flow-native-newer-healthy", [work(hours=9)], ago(minutes=30))
emit_flow_row("flow-native-newer-degraded", [work(hours=9)], ago(hours=2))
emit_flow_row("flow-native-exact-stall", [work(hours=9)], ago(minutes=60))
# A ledger that is not stalled keeps its own answer whatever native_seen says.
emit_flow_row("flow-native-ignored-when-not-stalled", [work(hours=1)], ago(hours=20))


def emit_coverage_row(name, audit):
    path = TMP / f"{name}.json"
    if audit is None:
        if path.exists():
            path.unlink()
    else:
        path.write_text(json.dumps(audit), encoding="utf-8")
    emit(
        name,
        {"operation": "coverage_row", "now": stamp(NOW), "audit": audit},
        alert.coverage_row(NOW, path),
    )


emit_coverage_row("coverage-missing", None)
emit_coverage_row("coverage-unparsable", {"checked_at": "yesterday", "gaps": []})
emit_coverage_row("coverage-no-checked-at", {"gaps": []})
emit_coverage_row("coverage-stale", {"checked_at": stamp(ago(hours=4)), "gaps": []})
emit_coverage_row("coverage-healthy", {"checked_at": stamp(ago(hours=1)), "gaps": [], "streak": 4})
emit_coverage_row(
    "coverage-failing",
    {
        "checked_at": stamp(ago(hours=1)),
        "gaps": [ordered({"kind": "merge_stalled", "repo": "o/r", "open": 3, "last_merge": None})],
    },
)
emit_coverage_row(
    "coverage-failing-streak",
    {
        "checked_at": stamp(ago(hours=1)),
        "gaps": [
            ordered({"kind": "pr_outside_review", "key": "DOT-1", "pr": 12, "reason": "draft"}),
        ],
        "streak": 2,
    },
)

GAPS = {
    "describe-pr-outside-review": ordered(
        {"kind": "pr_outside_review", "key": "DOT-101", "pr": 42, "reason": "delivery 対象外"}
    ),
    "describe-merge-stalled-no-merge": ordered(
        {"kind": "merge_stalled", "repo": "o/r", "open": 3, "last_merge": None}
    ),
    "describe-merge-stalled": ordered(
        {"kind": "merge_stalled", "repo": "o/r", "open": 2, "last_merge": stamp(ago(hours=5))}
    ),
    "describe-conflict-pileup": ordered(
        {"kind": "conflict_pileup", "repo": "o/r", "conflicting": ["#1", "#2", "#3"]}
    ),
    "describe-conflict-pileup-empty": ordered(
        {"kind": "conflict_pileup", "repo": "o/r", "conflicting": []}
    ),
    "describe-fallback": ordered({"kind": "unknown_kind", "detail": "長" * 90, "repo": "o/r"}),
}
for name, gap in GAPS.items():
    emit(name, {"operation": "describe_gap", "gap": gap}, alert.describe_gap(gap))

NEXT_ACTION = {
    "failing": "last_failure を読んで、その手順を直す。",
    "stale": "タスクの状態と PC のセッションを確認する。",
    "missing": "register-direct-controller-tasks.ps1 で登録し直す。",
}


def emit_card(name, row, next_action=""):
    emit(
        name,
        {"operation": "card_text", "row": row, "next_action": next_action},
        list(alert.card_text(row, next_action)),
    )


emit_card(
    "card-coverage-one-gap",
    ordered(
        {
            "controller": "review-coverage",
            "verdict": "healthy",
            "consecutive_failures": 2,
            "last_tick": stamp(ago(hours=1)),
            "gaps": [
                ordered({"kind": "merge_stalled", "repo": "o/r", "open": 2, "last_merge": stamp(ago(hours=5))}),
            ],
        }
    ),
)
emit_card("card-coverage-no-gaps", ordered({"controller": "review-coverage", "verdict": "healthy", "consecutive_failures": 0}))
emit_card(
    "card-coverage-many-gaps",
    ordered(
        {
            "controller": "review-coverage",
            "verdict": "failing",
            "consecutive_failures": 3,
            "last_tick": stamp(ago(hours=1)),
            "gaps": [
                ordered({"kind": "pr_outside_review", "key": f"DOT-{index}", "pr": 100 + index, "reason": "draft"})
                for index in range(1, 43)
            ],
        }
    ),
)
emit_card(
    "card-flow",
    ordered(
        {
            "controller": "work-flow",
            "verdict": "failing",
            "consecutive_failures": 7,
            "last_tick": stamp(ago(hours=7)),
            "last_failure": {"reason": "420 分間 todo 起動も fanout dispatch も、作業中の agent もない"},
        }
    ),
)
emit_card(
    "card-tick-work-queue",
    tick_row(
        controller="work-queue",
        verdict="failing",
        consecutive_failures=6,
        last_tick=stamp(ago(minutes=10)),
        last_failure={"reason": "RuntimeError: multica issue list timed out"},
    ),
    NEXT_ACTION["failing"],
)
emit_card(
    "card-tick-backlog-promoter",
    tick_row(
        controller="backlog-promoter",
        verdict="stale",
        consecutive_failures=0,
        last_tick=stamp(ago(hours=3)),
        last_failure=None,
    ),
    NEXT_ACTION["stale"],
)
emit_card(
    "card-tick-review-sentinel",
    tick_row(
        controller="review-sentinel",
        verdict="missing",
        consecutive_failures=0,
        last_tick=None,
    ),
    NEXT_ACTION["missing"],
)
emit_card(
    "card-tick-default-impact",
    tick_row(
        controller="promoter-tick",
        verdict="failing",
        consecutive_failures=12,
        last_tick=stamp(ago(hours=1)),
        last_failure={"reason": "失敗" * 120},
    ),
    NEXT_ACTION["failing"],
)
emit_card(
    "card-tick-long-row",
    tick_row(
        controller="work-queue",
        verdict="failing",
        consecutive_failures=6,
        last_tick=stamp(ago(minutes=10)),
        task="Direct work-queue tick",
        task_state="Ready",
        ticks=44,
        limit=10,
        by_health={"failed": 41, "ok": 3},
        last_failure={"at": stamp(ago(minutes=10)), "reason": "boom"},
        held_sources=[f"source-{index}" for index in range(1, 140)],
        in_flight={"minutes": 2.5, "over_limit": False, "started_at": stamp(ago(minutes=2))},
    ),
    NEXT_ACTION["failing"],
)
