"""Generate the synthetic parity fixtures by executing only the ported helpers.

The generator imports nothing but `log_aware_token_efficiency_common.py`; no
controller, wrapper, Multica call, file read or `~/.multica` lookup runs. Every
expected file is the module's own return value for the matching input, so a Rust
branch, threshold or evidence string that differs from Python fails the suite.

Each request is one call: `op` names the ported helper and the remaining fields
are its arguments, using Python's keyword names. A JSON `null` is Python's
`None`; an absent optional keyword is absent from the request.

Inputs are synthetic: `synthetic-controller`, `synthetic-agent` and `DOT-900n`
shaped values, no vault path, no captured session text and no real issue id.

Usage:
    python generate_expected.py <path-to>/log_aware_token_efficiency_common.py
"""

import argparse
import importlib.util
import json
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent


def load_module(path):
    spec = importlib.util.spec_from_file_location("log_aware_token_efficiency_common", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def percentile(values, fraction):
    return {
        "op": "nearest_rank_percentile",
        "values": values,
        "percentile": fraction,
    }


def work_units(events):
    return {"op": "summarize_work_unit_events", "events": events}


def score(**request):
    return {"op": "score_log_aware_recommendations", **request}


def kinds(rows):
    return [row["kind"] for row in rows]


def controllers(rows):
    return [row["controller"] for row in rows]


def cases(mod):
    """Yield `(name, request, expected)` for every fixture."""

    # ------------------------------------------------- nearest rank percentile

    yield (
        "percentile-empty-list",
        percentile([], 0.95),
        mod._nearest_rank_percentile([], 0.95),
    )
    yield (
        "percentile-single-value",
        percentile([42], 0.5),
        mod._nearest_rank_percentile([42], 0.5),
    )
    yield (
        "percentile-five-values-p95",
        percentile([1, 2, 3, 4, 5], 0.95),
        mod._nearest_rank_percentile([1, 2, 3, 4, 5], 0.95),
    )
    yield (
        "percentile-twenty-values-p95",
        percentile(list(range(1, 21)), 0.95),
        mod._nearest_rank_percentile(list(range(1, 21)), 0.95),
    )
    yield (
        "percentile-negative-clamps-to-zero",
        percentile([-7], 0.95),
        mod._nearest_rank_percentile([-7], 0.95),
    )
    yield (
        "percentile-negative-and-positive",
        percentile([-7, 3], 0.95),
        mod._nearest_rank_percentile([-7, 3], 0.95),
    )
    yield (
        "percentile-float-truncates-toward-zero",
        percentile([2.9], 0.95),
        mod._nearest_rank_percentile([2.9], 0.95),
    )
    yield (
        "percentile-boolean-true",
        percentile([True], 0.95),
        mod._nearest_rank_percentile([True], 0.95),
    )

    # ----------------------------------------------------- work-unit aggregate

    vault_events = [
        {
            "work_unit_terminal_signal": "split_required",
            "work_unit_kind": "patch",
            "run_duration_seconds": 900,
            "message_count": 410,
        },
        {
            "work_unit_terminal_signal": "stalled",
            "stall_reason_code": "repeated_hypothesis",
            "run_duration_seconds": 1800,
            "message_count": 500,
            "work_unit_override": True,
            "work_unit_split_required_count": 2,
        },
    ]
    yield (
        "work-unit-events-basic",
        work_units(vault_events),
        mod.summarize_work_unit_events(vault_events),
    )

    blank_events = [
        {
            "work_unit_terminal_signal": "",
            "work_unit_kind": "   ",
            "stall_reason_code": "\t",
        },
        {
            "work_unit_terminal_signal": None,
            "work_unit_kind": "verification",
            "run_duration_seconds": 0,
        },
        {},
    ]
    yield (
        "work-unit-blank-and-whitespace-signals-ignored",
        work_units(blank_events),
        mod.summarize_work_unit_events(blank_events),
    )

    truthy_override_events = [
        {"work_unit_override": True},
        {"work_unit_override": 1},
        {"work_unit_override": "true"},
        {"work_unit_override": False},
    ]
    yield (
        "work-unit-override-requires-literal-true",
        work_units(truthy_override_events),
        mod.summarize_work_unit_events(truthy_override_events),
    )

    missing_split_events = [
        {"work_unit_terminal_signal": "completed"},
        {"work_unit_split_required_count": None},
        {"work_unit_split_required_count": 4},
    ]
    yield (
        "work-unit-missing-admission-split-count",
        work_units(missing_split_events),
        mod.summarize_work_unit_events(missing_split_events),
    )

    negative_sample_events = [
        {"run_duration_seconds": -5, "message_count": -1},
        {"run_duration_seconds": 0, "message_count": 0},
    ]
    yield (
        "work-unit-negative-samples-excluded",
        work_units(negative_sample_events),
        mod.summarize_work_unit_events(negative_sample_events),
    )

    float_sample_events = [
        {"run_duration_seconds": 12.9, "message_count": 700.8},
        {"run_duration_seconds": 300, "message_count": 12},
    ]
    yield (
        "work-unit-float-samples-truncate",
        work_units(float_sample_events),
        mod.summarize_work_unit_events(float_sample_events),
    )

    boolean_sample_events = [
        {"run_duration_seconds": True, "message_count": False},
        {"run_duration_seconds": "40", "message_count": None},
    ]
    yield (
        "work-unit-boolean-samples-count-as-ints",
        work_units(boolean_sample_events),
        mod.summarize_work_unit_events(boolean_sample_events),
    )

    yield (
        "work-unit-empty-events",
        work_units([]),
        mod.summarize_work_unit_events([]),
    )

    # -------------------------------------------------------- token and cost

    token_summary = {
        "alpha-controller": {"total_tokens": 12345, "estimated_cost_usd": 1.5},
        "beta-controller": {"total_tokens": 999, "estimated_cost_usd": None},
        "gamma-controller": {"total_tokens": 0, "estimated_cost_usd": 4.0},
    }
    yield (
        "score-token-hotspot-cost-text",
        score(controller_summary=token_summary),
        mod.score_log_aware_recommendations(controller_summary=token_summary),
    )

    # ------------------------------------------------------- no-candidate churn

    churn_summary = {
        "todo-runner": {"no_candidate_count": 12, "no_candidate_rate": 0.55},
        "exact-threshold": {"no_candidate_count": 10, "no_candidate_rate": 0.5},
    }
    yield (
        "score-no-candidate-churn",
        score(controller_summary=churn_summary),
        mod.score_log_aware_recommendations(controller_summary=churn_summary),
    )

    churn_near_miss_summary = {
        "few-candidates": {"no_candidate_count": 9, "no_candidate_rate": 0.9},
        "low-rate": {"no_candidate_count": 40, "no_candidate_rate": 0.49},
    }
    yield (
        "score-no-candidate-near-miss",
        score(controller_summary=churn_near_miss_summary),
        mod.score_log_aware_recommendations(controller_summary=churn_near_miss_summary),
    )

    # ------------------------------------------------------------ duplicate cache

    duplicate_summary = {
        "alpha-controller": {"duplicate_prevented_count": 3},
        "beta-controller": {"duplicate_prevented_count": 2},
    }
    yield (
        "score-duplicate-cache-opportunity",
        score(controller_summary=duplicate_summary),
        mod.score_log_aware_recommendations(controller_summary=duplicate_summary),
    )

    duplicate_near_miss_summary = {"alpha-controller": {"duplicate_prevented_count": 2}}
    yield (
        "score-duplicate-prevented-near-miss",
        score(controller_summary=duplicate_near_miss_summary),
        mod.score_log_aware_recommendations(controller_summary=duplicate_near_miss_summary),
    )

    # -------------------------------------------------------------- scan budget

    scan_summary = {
        "alpha-controller": {"max_issues_scanned": 50, "avg_issues_scanned": 12.5},
        "beta-controller": {"max_issues_scanned": 80},
        "gamma-controller": {"max_issues_scanned": 49, "avg_issues_scanned": 30},
    }
    yield (
        "score-scan-budget-hotspot",
        score(controller_summary=scan_summary),
        mod.score_log_aware_recommendations(controller_summary=scan_summary),
    )

    scan_near_miss_summary = {"gamma-controller": {"max_issues_scanned": 49}}
    yield (
        "score-scan-budget-near-miss",
        score(controller_summary=scan_near_miss_summary),
        mod.score_log_aware_recommendations(controller_summary=scan_near_miss_summary),
    )

    # ------------------------------------------------- CodeRabbit prefilter split

    prefilter_effective = {
        "coderabbit-monitor": {
            "prefilter_skip_count": 5,
            "github_prs_checked_total": 2,
            "prs_checked_total": 20,
        }
    }
    yield (
        "score-coderabbit-prefilter-effective",
        score(controller_summary=prefilter_effective),
        mod.score_log_aware_recommendations(controller_summary=prefilter_effective),
    )

    prefilter_below_threshold = {
        "coderabbit-monitor": {
            "prefilter_skip_count": 4,
            "github_prs_checked_total": 2,
            "prs_checked_total": 20,
        }
    }
    yield (
        "score-coderabbit-prefilter-measurement-below-threshold",
        score(controller_summary=prefilter_below_threshold),
        mod.score_log_aware_recommendations(controller_summary=prefilter_below_threshold),
    )

    prefilter_more_checks_than_skips = {
        "coderabbit-monitor": {
            "prefilter_skip_count": 9,
            "github_prs_checked_total": 20,
            "prs_checked_total": 4,
        }
    }
    yield (
        "score-coderabbit-prefilter-measurement-checks-exceed-skips",
        score(controller_summary=prefilter_more_checks_than_skips),
        mod.score_log_aware_recommendations(
            controller_summary=prefilter_more_checks_than_skips
        ),
    )

    # -------------------------------------------------------- handoff cooldown

    cooldown_summary = {
        "review-feedback-harvester": {"cooldown_skip_count": 3},
    }
    yield (
        "score-handoff-cooldown-effective",
        score(controller_summary=cooldown_summary),
        mod.score_log_aware_recommendations(controller_summary=cooldown_summary),
    )

    cooldown_near_miss_summary = {
        "review-feedback-harvester": {"cooldown_skip_count": 2},
    }
    yield (
        "score-handoff-cooldown-near-miss",
        score(controller_summary=cooldown_near_miss_summary),
        mod.score_log_aware_recommendations(controller_summary=cooldown_near_miss_summary),
    )

    # ----------------------------------------------------------- session join

    orphan_join = {"orphan_session_count": 4}
    yield (
        "score-orphan-sessions",
        score(controller_summary={}, session_join=orphan_join),
        mod.score_log_aware_recommendations(controller_summary={}, session_join=orphan_join),
    )

    # ------------------------------------------------------------ live samples

    live = {
        "samples": [
            {
                "issue_key": "DOT-9001",
                "usage_mismatch": {
                    "live_total_tokens": 9000,
                    "local_total_tokens": 1000,
                },
            },
            {"issue_key": "DOT-9002", "usage_mismatch": None},
            {
                "usage_mismatch": {"live_total_tokens": 0, "local_total_tokens": 400},
            },
        ]
    }
    yield (
        "score-live-local-usage-mismatch",
        score(controller_summary={}, live_samples=live),
        mod.score_log_aware_recommendations(controller_summary={}, live_samples=live),
    )

    # ----------------------------------------------------------- daemon health

    downgraded_health = {
        "log_counts": {"warning": 3, "error": 0, "reconnect": 0},
        "findings": [
            {
                "code": "daemon_not_running_but_runtimes_online",
                "downgraded": True,
                "detail": {"daemon_status": "stopped", "runtimes_online": 2},
            }
        ],
    }
    yield (
        "score-daemon-health-noise",
        score(controller_summary={}, daemon_health=downgraded_health),
        mod.score_log_aware_recommendations(
            controller_summary={}, daemon_health=downgraded_health
        ),
    )

    action_health = {
        "log_counts": {"error": 0, "reconnect": 2},
        "findings": [
            {"code": "daemon_reconnect_loop", "detail": {"reconnects": 2}},
            {
                "code": "daemon_not_running",
                "detail": {"daemon_status": "stopped"},
                "suggested_action": "Start the daemon before the next scheduled run.",
            },
            {"code": "unrelated_code", "detail": {}},
        ],
    }
    yield (
        "score-daemon-health-action",
        score(controller_summary={}, daemon_health=action_health),
        mod.score_log_aware_recommendations(controller_summary={}, daemon_health=action_health),
    )

    # ------------------------------------------------------------- work units

    split_summary = {
        "terminal_signal_counts": {"split_required": 2},
        "admission_split_required_count": 3,
    }
    yield (
        "score-work-unit-split-pressure",
        score(controller_summary={}, work_unit_summary=split_summary),
        mod.score_log_aware_recommendations(
            controller_summary={}, work_unit_summary=split_summary
        ),
    )

    stall_summary = {
        "terminal_signal_counts": {"stalled": 2},
        "message_count_p95": 500,
    }
    yield (
        "score-productive-stall",
        score(controller_summary={}, work_unit_summary=stall_summary),
        mod.score_log_aware_recommendations(
            controller_summary={}, work_unit_summary=stall_summary
        ),
    )

    # -------------------------------------------------------- agent attribution

    cost_attribution = {
        "matched_token_rate": 0.99,
        "agent_summary": [
            {
                "agent": "synthetic-agent-a",
                "total_tokens": 2_000_000,
                "estimated_cost_usd": 12.0,
                "cost_share": 0.4,
                "cost_per_mapped_completion_usd": 2.0,
            },
            {
                "agent": "synthetic-agent-b",
                "total_tokens": 500_000,
                "estimated_cost_usd": 1.0,
                "cost_share": 0.05,
                "cost_per_mapped_completion_usd": 1.0,
            },
            {
                "agent": "synthetic-agent-c",
                "total_tokens": 900_000,
                "cost_share": 0.3,
            },
            {
                "agent": "synthetic-agent-d",
                "total_tokens": 5_000_000,
                "estimated_cost_usd": 20.0,
                "cost_share": 0.9,
                "cost_per_mapped_completion_usd": 4.0,
            },
        ],
    }
    yield (
        "score-agent-cost-hotspot-top3-slice",
        score(controller_summary={}, agent_task_attribution=cost_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=cost_attribution
        ),
    )

    gap_attribution = {
        "matched_token_rate": 0.85,
        "unmatched_tokens": 15000,
        "agent_summary": [],
    }
    yield (
        "score-agent-attribution-gap",
        score(controller_summary={}, agent_task_attribution=gap_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=gap_attribution
        ),
    )

    gap_near_miss_attribution = {
        "matched_token_rate": 0.9,
        "unmatched_tokens": 15000,
    }
    yield (
        "score-agent-attribution-gap-near-miss",
        score(controller_summary={}, agent_task_attribution=gap_near_miss_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=gap_near_miss_attribution
        ),
    )

    error_attribution = {
        "matched_token_rate": 0.99,
        "window_error_code_counts": {
            "usage_limit_reached": 3,
            "module_export_mismatch": 4,
            "idle_watchdog_timeout": 5,
            "pi_exit_status_1": 6,
        },
    }
    yield (
        "score-window-error-code-counts",
        score(controller_summary={}, agent_task_attribution=error_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=error_attribution
        ),
    )

    error_tie_attribution = {
        "matched_token_rate": 0.99,
        "window_error_code_counts": {
            "pi_exit_status_1": 3,
            "usage_limit_reached": 3,
        },
    }
    yield (
        "score-window-error-code-tie-keeps-key-order",
        score(controller_summary={}, agent_task_attribution=error_tie_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=error_tie_attribution
        ),
    )

    error_near_miss_attribution = {
        "matched_token_rate": 0.99,
        "window_error_code_counts": {
            "usage_limit_reached": 2,
            "unmapped_error_code": 9,
        },
    }
    yield (
        "score-window-error-code-near-miss",
        score(controller_summary={}, agent_task_attribution=error_near_miss_attribution),
        mod.score_log_aware_recommendations(
            controller_summary={}, agent_task_attribution=error_near_miss_attribution
        ),
    )

    # ------------------------------ boost before the sort, and the top_n slice

    boost_overtake = {
        "alpha-plain": {"total_tokens": 110},
        "coderabbit-monitor": {"duplicate_prevented_count": 100},
    }
    yield (
        "score-boost-overtakes-raw-rank",
        score(controller_summary=boost_overtake),
        mod.score_log_aware_recommendations(controller_summary=boost_overtake),
    )

    boost_truncation = {
        "coderabbit-monitor": {"duplicate_prevented_count": 5},
        "zeta-plain": {"total_tokens": 6},
    }
    yield (
        "score-boost-truncates-before-sorting",
        score(controller_summary=boost_truncation),
        mod.score_log_aware_recommendations(controller_summary=boost_truncation),
    )

    harvester_boost = {
        "review-feedback-harvester": {"cooldown_skip_count": 4},
        "alpha-plain": {"total_tokens": 4},
    }
    yield (
        "score-review-feedback-boost",
        score(controller_summary=harvester_boost),
        mod.score_log_aware_recommendations(controller_summary=harvester_boost),
    )

    truncation_summary = {
        "alpha-controller": {"total_tokens": 500},
        "beta-controller": {"total_tokens": 400},
        "gamma-controller": {"total_tokens": 300},
        "delta-controller": {"total_tokens": 200},
        "epsilon-controller": {"total_tokens": 100},
    }
    yield (
        "score-top-n-truncation",
        score(controller_summary=truncation_summary, top_n=3),
        mod.score_log_aware_recommendations(
            controller_summary=truncation_summary, top_n=3
        ),
    )

    yield (
        "score-empty-inputs",
        score(controller_summary={}),
        mod.score_log_aware_recommendations(controller_summary={}),
    )


def verify(name, expected):
    """Fail loudly when a fixture stops showing the behaviour its name claims."""

    def is_score():
        assert isinstance(expected, list)
        assert all("rank_key" not in row for row in expected), name

    checks = {
        "percentile-empty-list": lambda: expected == 0,
        "percentile-five-values-p95": lambda: expected == 5,
        "percentile-twenty-values-p95": lambda: expected == 19,
        "percentile-negative-clamps-to-zero": lambda: expected == 0,
        "percentile-negative-and-positive": lambda: expected == 3,
        "percentile-float-truncates-toward-zero": lambda: expected == 2,
        "percentile-boolean-true": lambda: expected == 1,
        "work-unit-events-basic": lambda: expected["override_count"] == 1
        and expected["admission_split_required_count"] == 2
        and expected["run_duration_p95_seconds"] == 1800
        and expected["terminal_signal_counts"]
        == {"split_required": 1, "stalled": 1},
        "work-unit-blank-and-whitespace-signals-ignored": lambda: expected[
            "terminal_signal_counts"
        ]
        == {}
        and expected["work_unit_kind_counts"] == {"verification": 1}
        and expected["stall_reason_counts"] == {},
        "work-unit-override-requires-literal-true": lambda: expected["override_count"] == 1,
        "work-unit-missing-admission-split-count": lambda: expected[
            "admission_split_required_count"
        ]
        == 4,
        "work-unit-negative-samples-excluded": lambda: expected[
            "run_duration_sample_count"
        ]
        == 1
        and expected["run_duration_max_seconds"] == 0,
        "work-unit-float-samples-truncate": lambda: expected["message_count_p95"] == 700
        and expected["message_count_max"] == 700,
        "work-unit-boolean-samples-count-as-ints": lambda: expected[
            "run_duration_sample_count"
        ]
        == 1
        and expected["run_duration_max_seconds"] == 1,
        "score-token-hotspot-cost-text": lambda: controllers(expected)
        == ["alpha-controller", "beta-controller"]
        and expected[0]["evidence"] == "total_tokens=12345 cost=$1.5"
        and expected[1]["evidence"] == "total_tokens=999 cost=unknown",
        "score-no-candidate-churn": lambda: kinds(expected)
        == ["no_candidate_churn", "no_candidate_churn"],
        "score-no-candidate-near-miss": lambda: expected == [],
        "score-duplicate-cache-opportunity": lambda: [(row["controller"], row["evidence"])
        for row in expected]
        == [("alpha-controller", "duplicate_prevented=3")],
        "score-duplicate-prevented-near-miss": lambda: expected == [],
        "score-scan-budget-hotspot": lambda: [(row["controller"], row["evidence"])
        for row in expected]
        == [
            ("beta-controller", "max_issues_scanned=80 avg=None"),
            ("alpha-controller", "max_issues_scanned=50 avg=12.5"),
        ],
        "score-scan-budget-near-miss": lambda: expected == [],
        "score-coderabbit-prefilter-effective": lambda: kinds(expected)
        == ["coderabbit_prefilter_effective"]
        and expected[0]["evidence"]
        == "prefilter_skips=5 github_prs_checked=2 github_checks_avoided=18",
        "score-coderabbit-prefilter-measurement-below-threshold": lambda: kinds(expected)
        == ["coderabbit_prefilter_measurement"],
        "score-coderabbit-prefilter-measurement-checks-exceed-skips": lambda: kinds(expected)
        == ["coderabbit_prefilter_measurement"]
        and expected[0]["evidence"]
        == "prefilter_skips=9 github_prs_checked=20 github_checks_avoided=0",
        "score-handoff-cooldown-effective": lambda: kinds(expected)
        == ["handoff_cooldown_effective"],
        "score-handoff-cooldown-near-miss": lambda: expected == [],
        "score-orphan-sessions": lambda: kinds(expected) == ["orphan_sessions"]
        and expected[0]["evidence"] == "orphan_session_count=4",
        "score-live-local-usage-mismatch": lambda: [row["evidence"] for row in expected]
        == [
            '{"live_total_tokens": 9000, "local_total_tokens": 1000}',
            '{"live_total_tokens": 0, "local_total_tokens": 400}',
        ]
        and controllers(expected)[0] == "DOT-9001"
        and controllers(expected)[1] == "live-usage",
        "score-daemon-health-noise": lambda: kinds(expected) == ["daemon_health_noise"]
        and expected[0]["evidence"]
        == '{"daemon_status": "stopped", "runtimes_online": 2}',
        "score-daemon-health-action": lambda: kinds(expected)
        == ["daemon_health_action", "daemon_health_action"]
        and expected[1]["suggested_action"]
        == "Start the daemon before the next scheduled run.",
        "score-work-unit-split-pressure": lambda: kinds(expected)
        == ["work_unit_split_pressure"]
        and expected[0]["evidence"] == "split_required=5",
        "score-productive-stall": lambda: kinds(expected) == ["productive_stall"]
        and expected[0]["evidence"] == "stalled=2 message_p95=500",
        "score-agent-cost-hotspot-top3-slice": lambda: [
            (row["controller"], row["evidence"]) for row in expected
        ]
        == [
            (
                "synthetic-agent-a",
                "cost=$12.0 share=0.4 cost_per_completion=$2.0",
            ),
            (
                "synthetic-agent-c",
                "cost=$0 share=0.3 cost_per_completion=$None",
            ),
        ],
        "score-agent-attribution-gap": lambda: kinds(expected) == ["agent_attribution_gap"]
        and expected[0]["evidence"] == "matched_token_rate=0.85 unmatched_tokens=15000",
        "score-agent-attribution-gap-near-miss": lambda: expected == [],
        "score-window-error-code-counts": lambda: [row["kind"] for row in expected]
        == [
            "opaque_pi_exit",
            "agent_idle_timeout",
            "bundle_dependency_failure",
            "provider_usage_limit",
        ],
        "score-window-error-code-tie-keeps-key-order": lambda: [row["kind"] for row in expected]
        == ["opaque_pi_exit", "provider_usage_limit"],
        "score-window-error-code-near-miss": lambda: expected == [],
        "score-boost-overtakes-raw-rank": lambda: controllers(expected)
        == ["coderabbit-monitor", "alpha-plain"],
        "score-boost-truncates-before-sorting": lambda: controllers(expected)
        == ["zeta-plain", "coderabbit-monitor"],
        "score-review-feedback-boost": lambda: controllers(expected)
        == ["review-feedback-harvester", "alpha-plain"],
        "score-top-n-truncation": lambda: len(expected) == 3,
        "score-empty-inputs": lambda: expected == [],
    }
    if name.startswith(("score-", "percentile-", "work-unit-")):
        if name.startswith("score-"):
            is_score()
    check = checks.get(name)
    if check is not None:
        assert check(), f"{name}: fixture no longer shows its claimed behaviour"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", help="path to log_aware_token_efficiency_common.py")
    args = parser.parse_args()
    mod = load_module(Path(args.module).resolve())

    names = []
    for name, request, expected in cases(mod):
        assert name not in names, f"duplicate case {name}"
        names.append(name)
        verify(name, expected)
        for suffix, document in (("input", request), ("expected", expected)):
            path = OUTPUT / f"{name}.{suffix}.json"
            text = json.dumps(document, ensure_ascii=False)
            path.write_text(text + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {len(names)} cases to {OUTPUT}")


if __name__ == "__main__":
    main()
