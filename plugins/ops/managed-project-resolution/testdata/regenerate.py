#!/usr/bin/env python3
"""Generate the resolution parity inputs and expected outputs from Python.

Every `*.input.json` here is generated too: its `projects` block is the
`managed_projects_registry.load_managed_projects` join of a registry fixture,
so the request is the registry crate's own output rather than a hand-written
dict. See `README.md` for the command.
"""

from __future__ import annotations

import dataclasses
import json
import tempfile
from pathlib import Path

from managed_projects_registry import (
    ManagedProject,
    load_managed_projects,
    projects_by_multica_id,
    resolve_managed_project,
)

TESTDATA = Path(__file__).resolve().parent
REGISTRY_TESTDATA = (
    Path(__file__).resolve().parents[2] / "managed-projects-registry" / "testdata"
)

BUILD_ID = "11111111-2222-3333-4444-555555555555"
PORTFOLIO_ID = "22222222-3333-4444-5555-666666666666"
UNKNOWN_ID = "33333333-4444-5555-6666-777777777777"

ALL_FOUR = "all-four-tables"
SINGLE_BACKTICK = "single-backtick-cell"


def load_registry_case(name: str) -> dict[str, ManagedProject]:
    """Run the registry join of a fixture from the registry crate's own testdata."""
    fixture = json.loads(
        (REGISTRY_TESTDATA / f"{name}.input.json").read_text(encoding="utf-8")
    )
    with tempfile.TemporaryDirectory(prefix="managed-project-resolution-parity-") as temp:
        root = Path(temp)
        (root / "registry.md").write_text(fixture["registry_markdown"], encoding="utf-8")
        return load_managed_projects(root, Path("registry.md"))


def to_json(value: object) -> object:
    """Render the request and the result as the JSON the binary carries."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return dataclasses.asdict(value)
    if isinstance(value, dict):
        return {key: to_json(item) for key, item in value.items()}
    return value


def cases() -> list[dict[str, object]]:
    all_four = load_registry_case(ALL_FOUR)
    single_backtick = load_registry_case(SINGLE_BACKTICK)
    core = all_four["core"]

    def resolve(
        name: str,
        registry: str,
        projects: dict[str, ManagedProject],
        issue: dict[str, object],
        project_key: str | None = None,
        projects_by_id: dict[str, ManagedProject] | None = None,
    ) -> dict[str, object]:
        request: dict[str, object] = {
            "op": "resolve_managed_project",
            "projects": projects,
            "issue": issue,
        }
        if project_key is not None:
            request["project_key"] = project_key
        if projects_by_id is not None:
            request["projects_by_id"] = projects_by_id
        return {"name": name, "registry_case": registry, "request": request}

    def index(
        name: str, registry: str, projects: dict[str, ManagedProject]
    ) -> dict[str, object]:
        request = {"op": "projects_by_multica_id", "projects": projects}
        return {"name": name, "registry_case": registry, "request": request}

    return [
        # Registry-join cases: the four-table join, including its empty-ID entry.
        resolve(
            "all-four-tables-key-first",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            project_key="portfolio",
        ),
        resolve(
            "all-four-tables-by-id",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            # `test_resolve_managed_project_by_project_id` passes the keyword
            # explicitly; an empty key must behave like an absent one.
            project_key="",
        ),
        resolve(
            "all-four-tables-empty-id-dropped",
            ALL_FOUR,
            all_four,
            {"project_id": ""},
        ),
        resolve("all-four-tables-absent-project-id", ALL_FOUR, all_four, {}),
        resolve(
            "all-four-tables-null-project-id",
            ALL_FOUR,
            all_four,
            {"project_id": None},
        ),
        resolve(
            "all-four-tables-unknown-id",
            ALL_FOUR,
            all_four,
            {"project_id": UNKNOWN_ID},
        ),
        resolve(
            "all-four-tables-other-fields-ignored",
            ALL_FOUR,
            all_four,
            {"id": "synthetic-issue", "project_id": PORTFOLIO_ID},
        ),
        # Key-first resolution details.
        resolve(
            "all-four-tables-whitespace-key",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            project_key="   ",
        ),
        resolve(
            "all-four-tables-trimmed-key",
            ALL_FOUR,
            all_four,
            {},
            project_key="  portfolio  ",
        ),
        resolve(
            "all-four-tables-unknown-key-falls-to-id",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            project_key="ghost",
        ),
        # A caller-supplied index wins, and is never filled in from projects.
        resolve(
            "all-four-tables-caller-index-wins",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            projects_by_id={BUILD_ID: core},
        ),
        resolve(
            "all-four-tables-caller-index-from-the-index",
            ALL_FOUR,
            all_four,
            {"project_id": PORTFOLIO_ID},
            project_key="",
            projects_by_id=projects_by_multica_id(all_four),
        ),
        resolve(
            "all-four-tables-caller-index-missing-key",
            ALL_FOUR,
            all_four,
            {"project_id": BUILD_ID},
            projects_by_id={},
        ),
        # The ID index itself.
        index("all-four-tables-project-index", ALL_FOUR, all_four),
        # The single-project join whose only ID normalizes away.
        resolve(
            "single-backtick-cell-key-resolution",
            SINGLE_BACKTICK,
            single_backtick,
            {},
            project_key="core",
        ),
        index("single-backtick-cell-project-index", SINGLE_BACKTICK, single_backtick),
    ]


def run(request: dict[str, object]) -> object:
    """Call the Python function the request names."""
    op = request["op"]
    projects = request["projects"]
    if op == "projects_by_multica_id":
        return projects_by_multica_id(projects)
    return resolve_managed_project(
        request["issue"],
        projects,
        project_key=request.get("project_key", ""),
        projects_by_id=request.get("projects_by_id"),
    )


def main() -> None:
    written = 0
    for case in cases():
        name = case["name"]
        request = case["request"]
        with (TESTDATA / f"{name}.input.json").open(
            "w", encoding="utf-8", newline="\n"
        ) as request_file:
            request_file.write(
                json.dumps(to_json(request), ensure_ascii=False, indent=2, sort_keys=True)
                + "\n"
            )
        with (TESTDATA / f"{name}.expected.json").open(
            "w", encoding="utf-8", newline="\n"
        ) as expected_file:
            expected_file.write(
                json.dumps(to_json(run(request)), ensure_ascii=False, indent=2, sort_keys=True)
                + "\n"
            )
        written += 1
        print(f"{name} ({case['registry_case']})")
    print(f"{written} cases")


if __name__ == "__main__":
    main()
