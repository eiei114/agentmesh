# Schedule collision parity

Each request is `{"op": ..., <fields>}`. The expected file is what the matching
`schedule_collision_common` function returns, or the kit error document
(`kind: "failed"`) for a `ValueError` / `KeyError` the function raises. The
crate takes the already-loaded Autopilot rows and agent-name map as fields;
`load_agent_name_map`, `load_live_inventory` and `resolve_multica_bin` (Multica
CLI wrapper work) are not ported. Inputs are synthetic: the three vault
fixtures under `Scripts/fixtures/schedule-collision/` carry no secrets or real
IDs, and rows are produced by the Python `flatten_autopilot_inventory`.

Request shapes follow the Python arguments: `day` is `YYYY-MM-DD`, `now` / `dt`
are ISO timestamps, `tick_minutes` defaults to 30, `timezone` defaults to
`Asia/Tokyo` and anything else is rejected with Python's message.
`fire_map_for_day` returns a list of `{"fire_at_jst", "rows"}` in the dict's
insertion order, since a JSON object cannot key on a datetime.
`classify_issue_run_presence` takes `stale_after_seconds` (default 7200).

From the repository root in Bash, with `VAULT_SCRIPTS` set to the vault's
`4_Project/Multica-Agent-Strategy/Scripts` directory, regenerate every input
and expected file (it first deletes the existing `*.json` here) with:

```bash
PYTHONPATH= python -B gen_schedule_collision.py
```

where `gen_schedule_collision.py` is the script below, saved in the repository
root (not committed).

<details><summary>gen_schedule_collision.py</summary>

```python
import json
import os
import sys
from datetime import date
from pathlib import Path

scripts = Path(os.environ["VAULT_SCRIPTS"])
sys.path.insert(0, str(scripts.parents[2] / "scripts"))
sys.path.insert(0, str(scripts))
import schedule_collision_common as C  # noqa: E402

FIXTURES = scripts / "fixtures" / "schedule-collision"
OUT = Path("plugins/ops/schedule-collision/testdata")
DAY = "2026-07-11"


def fixture(name):
    return json.loads((FIXTURES / f"inventory-2026-07-11-{name}.json").read_text(encoding="utf-8"))


def rows_of(name):
    payload = fixture(name)
    return C.flatten_autopilot_inventory(
        payload["autopilots"], agent_name_by_id=payload.get("agent_name_by_id") or {}, include_paused=True
    )


def day(text):
    return date.fromisoformat(text)


def now(text):
    return C.parse_dt(text)


OPS = {
    "controller_key_for_title": lambda r: C.controller_key_for_title(r["title"]),
    "normalize_runtime_lane": lambda r: C.normalize_runtime_lane(r.get("agent_name")),
    "valve_tick_start": lambda r: C.valve_tick_start(now(r["dt"]), tick_minutes=r.get("tick_minutes", 30)).isoformat(),
    "same_valve_tick": lambda r: C.same_valve_tick(now(r["left"]), now(r["right"]), tick_minutes=r.get("tick_minutes", 30)),
    "cron_matches_day": lambda r: C.cron_matches_day(r["cron_expression"], day(r["day"])),
    "expand_cron_fire_times": lambda r: [
        item.isoformat()
        for item in C.expand_cron_fire_times(r["cron_expression"], day=day(r["day"]), timezone_name=r.get("timezone", "Asia/Tokyo"))
    ],
    "flatten_autopilot_inventory": lambda r: C.flatten_autopilot_inventory(
        r["autopilots"], agent_name_by_id=r.get("agent_name_by_id"), include_paused=r.get("include_paused", False)
    ),
    "duplicate_trigger_findings": lambda r: C.duplicate_trigger_findings(r["rows"]),
    "fire_map_for_day": lambda r: [
        {"fire_at_jst": key.isoformat(), "rows": value} for key, value in C.fire_map_for_day(r["rows"], day=day(r["day"])).items()
    ],
    "overlapping_controller_windows": lambda r: C.overlapping_controller_windows(
        r["rows"], day=day(r["day"]), tick_minutes=r.get("tick_minutes", 30)
    ),
    "build_schedule_collision_report": lambda r: C.build_schedule_collision_report(
        r["rows"], day=day(r["day"]), tick_minutes=r.get("tick_minutes", 30)
    ),
    "classify_issue_run_presence": lambda r: C.classify_issue_run_presence(r["issue"], r["runs"], now=now(r["now"])),
    "active_runtime_controller_rows": lambda r: C.active_runtime_controller_rows(
        r["rows"], runtime_lane=r["runtime_lane"], now=now(r["now"]), tick_minutes=r.get("tick_minutes", 30)
    ),
    "evaluate_controller_admission": lambda r: C.evaluate_controller_admission(
        controller_key=r["controller_key"], rows=r["rows"], now=now(r["now"]), tick_minutes=r.get("tick_minutes", 30)
    ),
}

CASES = {}


def case(name, op, **fields):
    CASES[name] = {"op": op, **fields}


# controller_key_for_title
case("title-exact-promoter", "controller_key_for_title", title="Schedule - Backlog Promoter")
case("title-exact-todo", "controller_key_for_title", title="Schedule - Todo Runner")
case("title-substring-promoter", "controller_key_for_title", title="Nightly BACKLOG PROMOTER (spare)")
case("title-substring-todo", "controller_key_for_title", title="my Todo Runner copy")
case("title-no-controller", "controller_key_for_title", title="Schedule - Local Issue Import Seeder")

# normalize_runtime_lane
for name, agent in [
    ("spark-router", "Pi Spark Router"),
    ("spark-scout", "  PI SPARK SCOUT "),
    ("ace", "Pi Ace"),
    ("glm", "Pi GLM 5"),
    ("codex", "Codex Worker"),
    ("slug", "Some  Other_Agent!! v2"),
    ("symbols-only", "!!!"),
    ("blank", "   "),
    ("router-before-ace", "Spark Router Ace"),
]:
    case(f"lane-{name}", "normalize_runtime_lane", agent_name=agent)
case("lane-null", "normalize_runtime_lane", agent_name=None)
case("lane-empty", "normalize_runtime_lane", agent_name="")

# valve ticks
case("valve-start-first-half", "valve_tick_start", dt="2026-07-11T08:03:00+09:00")
case("valve-start-second-half", "valve_tick_start", dt="2026-07-11T08:45:59+09:00")
case("valve-start-from-utc", "valve_tick_start", dt="2026-07-10T23:31:05.250Z")
case("valve-start-ten-minute-tick", "valve_tick_start", dt="2026-07-11T08:47:00+09:00", tick_minutes=10)
case("valve-start-hour-tick", "valve_tick_start", dt="2026-07-11T08:47:00+09:00", tick_minutes=90)
case("valve-start-midnight-rollover", "valve_tick_start", dt="2026-07-10T15:00:00+00:00")
case("valve-same-tick", "same_valve_tick", left="2026-07-11T08:00:00+09:00", right="2026-07-11T08:29:59+09:00")
case("valve-different-tick", "same_valve_tick", left="2026-07-11T08:29:59+09:00", right="2026-07-11T08:30:00+09:00")
case("valve-same-tick-mixed-offsets", "same_valve_tick", left="2026-07-10T23:05:00Z", right="2026-07-11T08:25:00+09:00")

# cron
case("cron-comma-list-of-ranges", "expand_cron_fire_times", cron_expression="0 2-6,8-18 * * *", day="2026-08-02")
case("cron-comma-minutes", "expand_cron_fire_times", cron_expression="5,35 8 * * *", day=DAY)
case("cron-range-with-step", "expand_cron_fire_times", cron_expression="10-50/20 9-10 * * *", day=DAY)
case("cron-star-step", "expand_cron_fire_times", cron_expression="*/15 23 * * *", day=DAY)
case("cron-single-with-step", "expand_cron_fire_times", cron_expression="5/20 1 * * *", day=DAY)
case("cron-tz-prefix-same", "expand_cron_fire_times", cron_expression="TZ=Asia/Tokyo 30 1 * * *", day=DAY)
case("cron-cron-tz-prefix-same", "expand_cron_fire_times", cron_expression="CRON_TZ=Asia/Tokyo 30 1 * * *", day=DAY)
case("cron-tz-prefix-conflict", "expand_cron_fire_times", cron_expression="TZ=UTC 0 8 * * *", day=DAY)
case("cron-timezone-field-not-tokyo", "expand_cron_fire_times", cron_expression="0 8 * * *", day=DAY, timezone="UTC")
case("cron-tz-prefix-with-timezone-field", "expand_cron_fire_times", cron_expression="TZ=UTC 0 8 * * *", day=DAY, timezone="UTC")
case("cron-minute-out-of-range", "expand_cron_fire_times", cron_expression="60 8 * * *", day=DAY)
case("cron-hour-24-rejected", "expand_cron_fire_times", cron_expression="0 24 * * *", day=DAY)
case("cron-reversed-range", "expand_cron_fire_times", cron_expression="0 9-5 * * *", day=DAY)
case("cron-step-zero", "expand_cron_fire_times", cron_expression="*/0 8 * * *", day=DAY)
case("cron-invalid-field", "expand_cron_fire_times", cron_expression="0 eight * * *", day=DAY)
case("cron-empty-list-item", "expand_cron_fire_times", cron_expression="0,,5 8 * * *", day=DAY)
case("cron-four-fields", "expand_cron_fire_times", cron_expression="0 8 * *", day=DAY)
case("cron-six-fields", "expand_cron_fire_times", cron_expression="0 8 * * * *", day=DAY)
case("cron-only-prefix", "expand_cron_fire_times", cron_expression="TZ=Asia/Tokyo", day=DAY)
case("cron-month-not-matching", "expand_cron_fire_times", cron_expression="0 8 * 8 *", day=DAY)
case("cron-month-matching", "expand_cron_fire_times", cron_expression="0 8 * 7 *", day=DAY)
case("cron-feb-31-never-fires-in-february", "expand_cron_fire_times", cron_expression="0 0 31 2 *", day="2026-02-28")
case("cron-feb-31-day-matches", "cron_matches_day", cron_expression="0 0 31 2 *", day="2026-02-28")
case("cron-day-31-fires-in-july", "cron_matches_day", cron_expression="0 0 31 7 *", day="2026-07-31")
case("cron-day-31-rejected-for-30-day-month", "cron_matches_day", cron_expression="0 0 31 * *", day="2026-04-30")
case("cron-dom-and-dow-matches-dom-only", "cron_matches_day", cron_expression="0 9 11 * 1", day=DAY)  # Saturday the 11th
case("cron-dom-and-dow-matches-dow-only", "cron_matches_day", cron_expression="0 9 15 * 6", day=DAY)  # Saturday, not the 15th
case("cron-dom-and-dow-matches-neither", "cron_matches_day", cron_expression="0 9 15 * 1", day=DAY)
case("cron-dom-only", "cron_matches_day", cron_expression="0 9 12 * *", day=DAY)
case("cron-dow-only-match", "cron_matches_day", cron_expression="0 9 * * 6", day=DAY)
case("cron-dow-only-miss", "cron_matches_day", cron_expression="0 9 * * 1-5", day=DAY)
case("cron-dow-7-is-sunday", "cron_matches_day", cron_expression="0 9 * * 7", day="2026-07-12")
case("cron-dow-0-is-sunday", "cron_matches_day", cron_expression="0 9 * * 0", day="2026-07-12")
case("cron-dow-7-is-not-saturday", "cron_matches_day", cron_expression="0 9 * * 7", day=DAY)
case("cron-matches-invalid-field", "cron_matches_day", cron_expression="0 9 * * 8", day=DAY)
case("cron-matches-tz-prefix-conflict", "cron_matches_day", cron_expression="CRON_TZ=UTC 0 9 * * *", day=DAY)

# flatten
for fixture_name in ("0800-burst", "1600-burst", "staggered"):
    payload = fixture(fixture_name)
    case(
        f"flatten-{fixture_name}-include-paused",
        "flatten_autopilot_inventory",
        autopilots=payload["autopilots"],
        agent_name_by_id=payload.get("agent_name_by_id") or {},
        include_paused=True,
    )
case(
    "flatten-synthetic-active-only",
    "flatten_autopilot_inventory",
    agent_name_by_id={"a1": "Pi Ace", "a2": "Codex"},
    autopilots=[
        {"id": "ap-cron-only", "title": "Schedule - Todo Runner", "status": "active", "assignee_id": "a1",
         "cron_expression": "0 * * * *", "trigger_id": "t-synth", "trigger_label": "synth",
         "last_run_status": "RUNNING", "last_run_at": "2026-07-11T08:00:00+09:00", "next_run_at": "2026-07-11T09:00:00+09:00"},
        {"id": "ap-paused", "title": "Schedule - Paused", "status": "paused", "assignee_id": "a2",
         "triggers": [{"id": "t1", "enabled": True, "kind": "schedule", "cron_expression": "5 5 * * *"}]},
        {"id": "ap-unknown-agent", "title": "Custom Backlog Promoter", "status": "active", "assignee_id": "ghost",
         "triggers": [{"id": "t2", "enabled": True, "kind": "schedule", "cron_expression": "1 1 * * *", "timezone": "Asia/Tokyo",
                       "next_run_at": "2026-07-12T01:01:00+09:00"}]},
        {"id": "ap-no-assignee", "title": "Plain", "status": "active",
         "triggers": [{"id": "t3", "enabled": True, "cron_expression": "2 2 * * *"}]},
        {"id": "ap-disabled", "title": "Disabled", "status": "active", "assignee_id": "a1",
         "triggers": [{"id": "t4", "enabled": False, "kind": "schedule", "cron_expression": "3 3 * * *"}]},
        {"id": "ap-webhook", "title": "Webhook", "status": "active", "assignee_id": "a1",
         "triggers": [{"id": "t5", "enabled": True, "kind": "webhook", "cron_expression": "4 4 * * *"}]},
        {"id": "ap-no-triggers", "title": "Nothing", "status": "active", "assignee_id": "a1"},
        "not-an-autopilot",
    ],
)
case(
    "flatten-synthetic-include-paused",
    "flatten_autopilot_inventory",
    include_paused=True,
    agent_name_by_id={"a2": "Codex"},
    autopilots=[
        {"id": "ap-paused", "title": "Schedule - Paused", "status": "paused", "assignee_id": "a2",
         "triggers": [{"id": "t1", "enabled": True, "kind": "schedule", "cron_expression": "5 5 * * *"}]},
        {"id": "ap-archived", "title": "Archived", "status": "archived", "assignee_id": "a2",
         "triggers": [{"id": "t6", "enabled": True, "kind": "schedule", "cron_expression": "6 6 * * *"}]},
    ],
)
case("flatten-empty", "flatten_autopilot_inventory", autopilots=[])

# rows derived from the fixtures
burst, burst16, staggered = rows_of("0800-burst"), rows_of("1600-burst"), rows_of("staggered")
case("duplicates-0800-burst", "duplicate_trigger_findings", rows=burst)
case("duplicates-none-staggered", "duplicate_trigger_findings", rows=staggered)
case("fire-map-small", "fire_map_for_day", rows=burst[:3], day=DAY)
case("fire-map-skips-rows-without-cron", "fire_map_for_day", rows=[{**staggered[0], "cron_expression": ""}], day=DAY)
case("fire-map-bad-cron", "fire_map_for_day", rows=[{**staggered[0], "cron_expression": "99 * * * *"}], day=DAY)
case("fire-map-timezone-not-tokyo", "fire_map_for_day", rows=[{**staggered[0], "timezone": "UTC"}], day=DAY)
case("overlaps-0800-burst", "overlapping_controller_windows", rows=burst, day=DAY)
case("overlaps-1600-burst", "overlapping_controller_windows", rows=burst16, day=DAY)
case("overlaps-none-staggered", "overlapping_controller_windows", rows=staggered, day=DAY)
case("overlaps-hour-tick", "overlapping_controller_windows", rows=staggered, day=DAY, tick_minutes=60)
case("report-0800-burst", "build_schedule_collision_report", rows=burst, day=DAY)
case("report-1600-burst", "build_schedule_collision_report", rows=burst16, day=DAY)
case("report-staggered", "build_schedule_collision_report", rows=staggered, day=DAY)
case("report-empty", "build_schedule_collision_report", rows=[], day=DAY)
case("report-saturday-only-dow", "build_schedule_collision_report", rows=[{**staggered[0], "cron_expression": "0 9 * * 1"}], day=DAY)
case("report-missing-key", "build_schedule_collision_report", rows=[{"cron_expression": "0 9 * * *"}], day=DAY)

# run presence
base_now = "2026-07-11T16:05:00+09:00"
case("presence-queued", "classify_issue_run_presence", issue={"status": "todo"},
     runs=[{"id": "run-1", "status": "queued", "created_at": base_now}], now=base_now)
case("presence-active", "classify_issue_run_presence", issue={"status": "in_progress"},
     runs=[{"id": "run-2", "status": "running", "started_at": base_now}], now=base_now)
case("presence-stale-in-progress", "classify_issue_run_presence", issue={"status": "in_progress"},
     runs=[{"id": "run-3", "status": "failed", "started_at": "2026-07-11T10:00:00+09:00"}], now=base_now)
case("presence-recent-terminal-run-is-stale", "classify_issue_run_presence", issue={"status": "in_progress"},
     runs=[{"id": "run-4", "status": "completed", "started_at": "2026-07-11T16:00:00+09:00"}], now=base_now)
case("presence-no-runs-in-progress", "classify_issue_run_presence", issue={"status": "in_progress"}, runs=[], now=base_now)
case("presence-no-runs-todo", "classify_issue_run_presence", issue={"status": "todo"}, runs=[], now=base_now)
case("presence-latest-wins-and-mixed", "classify_issue_run_presence", issue={"status": "in_progress"},
     runs=[
         {"id": "a", "status": "Queued", "started_at": "2026-07-11T15:00:00+09:00"},
         {"id": "b", "status": "in_progress", "started_at": "2026-07-11T15:30:00+09:00"},
         {"id": "c", "status": "failed", "created_at": "2026-07-11T16:00:00+09:00"},
         "skipped",
     ], now=base_now)

# active controller rows and admission
case("active-rows-by-status", "active_runtime_controller_rows", rows=[
    {"autopilot_id": "x", "runtime_lane": "spark-router", "last_run_status": "running"},
    {"autopilot_id": "y", "runtime_lane": "spark-router", "last_run_status": "completed"},
    {"autopilot_id": "z", "runtime_lane": "codex", "last_run_status": "running"},
], runtime_lane="spark-router", now="2026-07-11T08:03:00+09:00")
case("active-rows-by-tick", "active_runtime_controller_rows", rows=[
    {"autopilot_id": "x", "runtime_lane": "spark-router", "last_run_status": "completed", "last_run_at": "2026-07-11T08:10:00+09:00"},
    {"autopilot_id": "y", "runtime_lane": "spark-router", "last_run_status": "completed", "last_run_at": "2026-07-11T07:59:00+09:00"},
    {"autopilot_id": "z", "runtime_lane": "spark-router", "last_run_at": "not a time"},
    {"autopilot_id": "w", "runtime_lane": "spark-router", "last_run_at": None},
], runtime_lane="spark-router", now="2026-07-10T23:20:00Z")
case("admit-blocked-when-runtime-active", "evaluate_controller_admission", controller_key="todo-runner", rows=burst,
     now="2026-07-11T08:03:00+09:00")
case("admit-staggered-promoter", "evaluate_controller_admission", controller_key="backlog-promoter", rows=staggered,
     now="2026-07-11T08:20:00+09:00")
case("admit-staggered-todo-runner", "evaluate_controller_admission", controller_key="todo-runner", rows=staggered,
     now="2026-07-11T08:30:00+09:00")
case("admit-controller-not-in-inventory", "evaluate_controller_admission", controller_key="todo-runner",
     rows=[{"autopilot_id": "other", "autopilot_title": "Other", "controller_key": None, "runtime_lane": "codex"}],
     now="2026-07-11T08:03:00+09:00")
case("admit-unknown-controller-key", "evaluate_controller_admission", controller_key="mystery", rows=staggered,
     now="2026-07-11T08:03:00+09:00")
case("admit-matches-by-title-only", "evaluate_controller_admission", controller_key="todo-runner",
     rows=[{"autopilot_id": "t", "autopilot_title": "Schedule - Todo Runner", "controller_key": None, "controller_class": True,
            "runtime_lane": "spark-router", "cron_expression": "30 1-17 * * *", "timezone": "Asia/Tokyo"}],
     now="2026-07-11T09:30:00+09:00")
case("admit-todo-precedes-later-review-harvester", "evaluate_controller_admission", controller_key="todo-runner", rows=[
    {"autopilot_id": "todo", "autopilot_title": "Schedule - Todo Runner", "controller_key": "todo-runner", "controller_class": True,
     "runtime_lane": "spark-router", "cron_expression": "30 1-17 * * *", "timezone": "Asia/Tokyo", "last_run_at": None, "last_run_status": None},
    {"autopilot_id": "harvester", "autopilot_title": "Schedule - Review Feedback Harvester", "controller_key": None, "controller_class": True,
     "runtime_lane": "spark-router", "cron_expression": "50 9-17/2 * * *", "timezone": "Asia/Tokyo", "last_run_at": None, "last_run_status": None},
], now="2026-07-11T09:30:00+09:00")
case("admit-blocked-by-last-run-in-same-tick", "evaluate_controller_admission", controller_key="backlog-promoter", rows=[
    {"autopilot_id": "p", "autopilot_title": "Schedule - Backlog Promoter", "controller_key": "backlog-promoter", "controller_class": True,
     "runtime_lane": "codex", "cron_expression": "20 8 * * *", "timezone": "Asia/Tokyo"},
    {"autopilot_id": "q", "autopilot_title": "Schedule - Todo Runner", "controller_key": "todo-runner", "controller_class": True,
     "runtime_lane": "codex", "cron_expression": "30 8 * * *", "timezone": "Asia/Tokyo",
     "last_run_status": "completed", "last_run_at": "2026-07-11T08:05:00+09:00"},
], now="2026-07-11T08:20:00+09:00")
case("admit-bad-cron-in-inventory", "evaluate_controller_admission", controller_key="todo-runner", rows=[
    {"autopilot_id": "t", "autopilot_title": "Schedule - Todo Runner", "controller_key": "todo-runner", "controller_class": True,
     "runtime_lane": "codex", "cron_expression": "61 * * * *", "timezone": "Asia/Tokyo"},
], now="2026-07-11T08:20:00+09:00")


def run(request):
    try:
        return OPS[request["op"]](request)
    except (ValueError, KeyError) as error:
        message = error.args[0] if isinstance(error, ValueError) else str(error)
        return {"error": {"kind": "failed", "message": str(message)}}


def dump(path, value):
    path.write_text(json.dumps(value, ensure_ascii=True, indent=2) + "\n", encoding="utf-8", newline="\n")


OUT.mkdir(parents=True, exist_ok=True)
for old in OUT.glob("*.json"):
    old.unlink()
for name, request in CASES.items():
    dump(OUT / f"{name}.input.json", request)
    dump(OUT / f"{name}.expected.json", run(request))
print(f"wrote {len(CASES)} cases")
```

</details>

Verify with `cargo test -p agentmesh-ops-schedule-collision`.

## Known differences from Python

- Rows and requests are expected to hold strings where Python holds strings;
  other scalar shapes are stringified like `str()` for integers and booleans,
  and floats or containers in string fields are not supported.
- `\d` in cron fields matches ASCII digits only; Python also accepts other
  Unicode decimal digits.
- `parse_dt` reads `YYYY-MM-DD` / `YYYYMMDD`, one separator character,
  `HH[:MM[:SS[.f]]]` (or compact), `Z` or `±HH[[:]MM[[:]SS]]`. A timestamp
  without an offset is read as JST (the vault machine's zone), and anything
  unreadable is `None` as in Python. Exotic `fromisoformat` forms (ISO week
  dates, a space before the offset) are not supported.
- `tick_minutes` must be a positive integer; Python raises on `0` and returns
  odd minutes for negatives.
- A malformed `day` or `now` is an `invalid_request` error (Python raises in the
  wrapper before reaching the function).
