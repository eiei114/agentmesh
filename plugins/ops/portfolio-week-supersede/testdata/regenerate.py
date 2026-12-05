#!/usr/bin/env python3
"""Generate the weekly-portfolio supersede parity inputs and expected outputs.

Every file here is produced by the vault implementation, never by hand. See
`README.md` for the command and for the Python cases each one reuses.
"""

from __future__ import annotations

import json
from datetime import datetime
from pathlib import Path

from autopilot_common import (
    collect_superseded_weekly_portfolio_actions,
    compare_iso_weeks,
    parse_iso_week,
    parse_portfolio_same_scope_key,
    portfolio_week_and_scope,
)

TESTDATA = Path(__file__).resolve().parent
FAMILY = "weekly-portfolio-maintenance"
NOW = "2026-08-22T09:30:00+09:00"


def portfolio(
    *,
    status: str = "todo",
    scope: str | None = "scope-a",
    week: str | None = "2026-W32",
    identifier: str | None = None,
    issue_id: str | None = None,
    family: str | None = FAMILY,
    key: str | None = None,
    key_scope: str | None = None,
    key_week: str | None = None,
    packed: bool = False,
) -> dict:
    """One synthetic weekly-portfolio issue row."""
    metadata: dict[str, object] = {}
    if family is not None:
        metadata["scheduled_task_family"] = family
    if scope is not None:
        metadata["scheduled_task_scope"] = scope
    if week is not None:
        metadata["seed_week"] = week
    if key is not None:
        metadata["same_scope_key"] = key
    elif key_scope is not None and key_week is not None:
        metadata["same_scope_key"] = f"{family}:{key_scope}:{key_week}"
    row: dict[str, object] = {
        "id": issue_id if issue_id is not None else f"id-{scope}-{week}",
        "status": status,
        "metadata": json.dumps(metadata) if packed else metadata,
    }
    if identifier is not None:
        row["identifier"] = identifier
    return row


def op(name: str, **fields: object) -> dict[str, object]:
    return {"op": name, **fields}


def cases() -> list[dict[str, object]]:
    return [
        # `parse_portfolio_same_scope_key`: the key is trimmed and matched in
        # full, and the family itself is not checked here.
        {
            "name": "parse-key-trimmed",
            "request": op(
                "parse_portfolio_same_scope_key",
                key=f"  {FAMILY}:scope-a:2026-W32  ",
            ),
        },
        {
            "name": "parse-key-other-family",
            "request": op(
                "parse_portfolio_same_scope_key", key="other-family:scope-a:2026-W01"
            ),
        },
        {
            "name": "parse-key-short-week",
            "request": op(
                "parse_portfolio_same_scope_key", key=f"{FAMILY}:scope-a:2026-W3"
            ),
        },
        {
            "name": "parse-key-extra-segment",
            "request": op(
                "parse_portfolio_same_scope_key", key="a:b:scope-a:2026-W01"
            ),
        },
        {
            "name": "parse-key-empty-family",
            "request": op("parse_portfolio_same_scope_key", key=":scope-a:2026-W01"),
        },
        {
            "name": "parse-key-empty-scope",
            "request": op(
                "parse_portfolio_same_scope_key", key=f"{FAMILY}::2026-W01"
            ),
        },
        {
            "name": "parse-key-no-week",
            "request": op("parse_portfolio_same_scope_key", key=f"{FAMILY}:scope-a"),
        },
        {"name": "parse-key-empty", "request": op("parse_portfolio_same_scope_key", key="")},
        {"name": "parse-key-null", "request": op("parse_portfolio_same_scope_key", key=None)},
        # `parse_iso_week`: `YYYY-Wnn` only, trimmed first.
        {"name": "parse-week-ok", "request": op("parse_iso_week", week="2026-W32")},
        {"name": "parse-week-trimmed", "request": op("parse_iso_week", week=" 2026-W32 ")},
        {"name": "parse-week-short", "request": op("parse_iso_week", week="2026-W3")},
        {"name": "parse-week-not-a-week", "request": op("parse_iso_week", week="next-week")},
        {"name": "parse-week-zero", "request": op("parse_iso_week", week="0000-W00")},
        # `compare_iso_weeks`: an unparseable side is equal, never older.
        {
            "name": "compare-earlier",
            "request": op("compare_iso_weeks", left="2026-W32", right="2026-W34"),
        },
        {
            "name": "compare-later",
            "request": op("compare_iso_weeks", left="2026-W34", right="2026-W32"),
        },
        {
            "name": "compare-equal",
            "request": op("compare_iso_weeks", left="2026-W34", right="2026-W34"),
        },
        {
            "name": "compare-unparseable-left",
            "request": op("compare_iso_weeks", left="2026-W3", right="2026-W34"),
        },
        {
            "name": "compare-unparseable-right",
            "request": op("compare_iso_weeks", left="2026-W32", right="next-week"),
        },
        {
            "name": "compare-year-boundary",
            "request": op("compare_iso_weeks", left="2025-W52", right="2026-W01"),
        },
        # `portfolio_week_and_scope`: the family is required, the key fills in
        # what the explicit metadata leaves out.
        {
            "name": "week-scope-from-key",
            "request": op(
                "portfolio_week_and_scope",
                issue={
                    "id": "id-scope-a-2026-W32",
                    "metadata": {
                        "scheduled_task_family": FAMILY,
                        "same_scope_key": f"{FAMILY}:scope-a:2026-W32",
                    },
                },
            ),
        },
        {
            "name": "week-scope-explicit-wins",
            "request": op(
                "portfolio_week_and_scope",
                issue=portfolio(
                    scope="scope-b",
                    week="2026-W31",
                    key_scope="scope-a",
                    key_week="2026-W30",
                ),
            ),
        },
        {
            "name": "week-scope-other-family",
            "request": op(
                "portfolio_week_and_scope",
                issue=portfolio(family="weekly-summary", week="2026-W40"),
            ),
        },
        {
            "name": "week-scope-no-family",
            "request": op(
                "portfolio_week_and_scope", issue=portfolio(family=None)
            ),
        },
        {
            "name": "week-scope-no-week",
            "request": op(
                "portfolio_week_and_scope",
                issue={
                    "id": "id-scope-a-none",
                    "metadata": {
                        "scheduled_task_family": FAMILY,
                        "scheduled_task_scope": "scope-a",
                    },
                },
            ),
        },
        {
            "name": "week-scope-packed-metadata",
            "request": op(
                "portfolio_week_and_scope",
                issue=portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32", packed=True),
            ),
        },
        {
            "name": "week-scope-issue-wrapper",
            "request": op(
                "portfolio_week_and_scope",
                issue={
                    "issue": {
                        "id": "id-scope-a-2026-W32",
                        "metadata": {
                            "scheduled_task_family": FAMILY,
                            "scheduled_task_scope": "scope-a",
                            "seed_week": "2026-W32",
                        },
                    }
                },
            ),
        },
        # `collect_superseded_weekly_portfolio_actions`
        {
            "name": "collect-supersedes-older-todos",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(week="2026-W33", identifier="AM-SCOPE-A-2026W33"),
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                    portfolio(week="2026-W34", identifier="AM-SCOPE-A-2026W34"),
                ],
            ),
        },
        {
            "name": "collect-keeps-latest-week-todo",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                    portfolio(week="2026-W34", identifier="AM-SCOPE-A-2026W34"),
                ],
            ),
        },
        {
            "name": "collect-ignores-in-progress-and-in-review",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(
                        status="in_progress",
                        week="2026-W33",
                        identifier="AM-SCOPE-A-2026W33",
                    ),
                    portfolio(
                        status="in_review",
                        week="2026-W34",
                        identifier="AM-SCOPE-A-2026W34",
                    ),
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                ],
            ),
        },
        {
            "name": "collect-scopes-are-independent",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(scope="scope-a", week="2026-W32"),
                    portfolio(scope="scope-b", week="2026-W32"),
                ],
            ),
        },
        {
            # A naive string comparison would call 2026-W3 older than 2026-W32
            # and supersede it; Python treats the unparseable week as equal.
            "name": "collect-unparseable-week-is-not-older",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(week="2026-W3", identifier="AM-SCOPE-A-2026W3"),
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                ],
            ),
        },
        {
            "name": "collect-backlog-superseded",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(status="backlog", week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                    portfolio(week="2026-W34", identifier="AM-SCOPE-A-2026W34"),
                ],
            ),
        },
        {
            # A done issue is dropped before grouping, so its newer week never
            # becomes the scope's latest and the open issue stays.
            "name": "collect-terminal-status-ignored",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(status="done", week="2026-W40", identifier="AM-SCOPE-A-2026W40"),
                    portfolio(status="archived", week="2026-W39", identifier="AM-SCOPE-A-2026W39"),
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                ],
            ),
        },
        {
            "name": "collect-issue-key-falls-back-to-id",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(week="2026-W32", issue_id="id-without-identifier"),
                    portfolio(week="2026-W34", issue_id="id-latest"),
                ],
            ),
        },
        {
            # The action list is sorted by issue_key, never by scope order.
            "name": "collect-sorts-by-issue-key",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(scope="scope-a", week="2026-W34", identifier="AM-Z-LATEST"),
                    portfolio(scope="scope-a", week="2026-W32", identifier="AM-Z-2026W32"),
                    portfolio(scope="scope-b", week="2026-W33", identifier="AM-A-LATEST"),
                    portfolio(scope="scope-b", week="2026-W32", identifier="AM-A-2026W32"),
                ],
            ),
        },
        {
            "name": "collect-now-is-injected",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now="2026-01-02T03:04:05.500000+09:00",
                issues=[
                    portfolio(week="2026-W01", identifier="AM-SCOPE-A-2026W01"),
                    portfolio(week="2026-W02", identifier="AM-SCOPE-A-2026W02"),
                ],
            ),
        },
        {
            "name": "collect-other-family-ignored",
            "request": op(
                "collect_superseded_weekly_portfolio_actions",
                now=NOW,
                issues=[
                    portfolio(family="weekly-summary", week="2026-W40"),
                    portfolio(week="2026-W32", identifier="AM-SCOPE-A-2026W32"),
                ],
            ),
        },
        {
            "name": "collect-empty",
            "request": op("collect_superseded_weekly_portfolio_actions", now=NOW, issues=[]),
        },
    ]


def run(request: dict[str, object]) -> object:
    """Call the Python function the request names."""
    name = request["op"]
    if name == "parse_portfolio_same_scope_key":
        return parse_portfolio_same_scope_key(request["key"])
    if name == "parse_iso_week":
        return parse_iso_week(request["week"])
    if name == "compare_iso_weeks":
        return compare_iso_weeks(request["left"], request["right"])
    if name == "portfolio_week_and_scope":
        return portfolio_week_and_scope(request["issue"])
    actions = collect_superseded_weekly_portfolio_actions(
        request["issues"], now=datetime.fromisoformat(request["now"])
    )
    return {"actions": actions}


def write(path: Path, document: object) -> None:
    with path.open("w", encoding="utf-8", newline="\n") as handle:
        handle.write(json.dumps(document, ensure_ascii=False, indent=2, sort_keys=True) + "\n")


def main() -> None:
    written = 0
    for case in cases():
        name = case["name"]
        request = case["request"]
        write(TESTDATA / f"{name}.input.json", request)
        write(TESTDATA / f"{name}.expected.json", run(request))
        written += 1
        print(f"{name} ({request['op']})")
    print(f"{written} cases")


if __name__ == "__main__":
    main()
