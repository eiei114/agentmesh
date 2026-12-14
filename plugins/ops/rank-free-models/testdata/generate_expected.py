"""Regenerate the parity fixtures from the vault's `rank-free-models.py`.

Usage (from the repository root, Git Bash):

    python plugins/ops/rank-free-models/testdata/generate_expected.py \
      "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/rank-free-models.py"

The script imports the real module by path and calls its own `score`,
`evaluate`, `task_models` and `render_summary` for each synthetic request. For
`evaluate` the request carries the zero-cost flag the controller computes with
`free_model_slot.zero_cost(meta)`, so the generator imports that one function
from the same source directory instead of reimplementing it.

Every value is synthetic: no real catalog, benchmark, agent or issue data, no
provider model IDs, no paths and no secrets.
"""
import importlib.util
import json
import sys
from pathlib import Path

if len(sys.argv) != 2:
    raise SystemExit(__doc__)
SCRIPT = Path(sys.argv[1]).resolve()
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("rank_free_models", SCRIPT)
R = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(R)

import free_model_slot as SLOT  # noqa: E402  (only `zero_cost` is used)

OUT = Path(__file__).resolve().parent
CASES = []

METRIC_SOURCE = {
    "epoch_mirrorcode": "epoch",
    "epoch_swe_verified": "epoch",
    "epoch_gpqa": "epoch",
    "aider_polyglot": "aider",
    "arena_agent": "arena_agent",
    "arena_webdev": "arena_webdev",
    "vendor_deepswe": "llm_stats",
    "vendor_swe_verified": "llm_stats",
    "hf_lightning_swe": "hf_lightning",
}


def add(name, request, expected):
    CASES.append((name, request, expected))


def metric(metric_name, status, raw=None, percentile=None):
    return {
        "status": status,
        "entry_id": None if status != "matched" else "example-entry",
        "raw": raw,
        "percentile": percentile,
        "normalized": (raw / 100 if metric_name in R.VENDOR_METRICS else percentile)
        if status == "matched" else None,
        "source": METRIC_SOURCE[metric_name],
        "stale": False,
        "evidence_kind": "vendor-reported" if metric_name in R.VENDOR_METRICS else "independent",
    }


def benchmark(overrides, status="matched", identity="example-alpha"):
    sources = {name: metric(name, "no_alias") for name in R.WEIGHTS}
    sources.update(overrides)
    quality = sum(
        weight * (sources[name]["normalized"] if sources[name]["normalized"] is not None else R.PRIOR)
        for name, weight in R.WEIGHTS.items()
    )
    return {"status": status, "identity": identity, "sources": sources, "quality": quality}


def signals(completed=0, failed_non_infra=0, infra=0):
    return {"completed": completed, "failed_non_infra": failed_non_infra, "infra": infra}


def catalog_meta(tool_call=True, status=None, cost=None, limit=None):
    meta = {
        "id": "example-alpha",
        "family": "example",
        "release_date": "2026-11-01",
        "tool_call": tool_call,
        "cost": {"input": 0, "output": 0} if cost is None else cost,
        "limit": {"context": 200000, "output": 32000} if limit is None else limit,
    }
    if status is not None:
        meta["status"] = status
    return meta


def row(model, meta, available, exhausted, bench, sig):
    """A row exactly as the controller builds it: evaluate, then match, then score."""
    row = R.evaluate(model, meta, set(available), exhausted=set(exhausted))
    row["benchmark"] = bench
    row["real_runs"] = sig
    row["score"] = R.score(row)
    return row


def source(credit, status="live", stale=False, fetched_at="2026-11-30T00:00:00+00:00",
           age_seconds=3600, error=None):
    entry = {"url": "https://example.invalid/source", "credit": credit, "metrics": {},
             "evidence_kind": "independent", "stale": stale, "fetched_at": fetched_at,
             "age_seconds": age_seconds, "status": status}
    if error is not None:
        entry["error"] = error
    return entry


def sources(live=True):
    if not live:
        return {
            name: source(credit, status="unavailable", fetched_at=None, age_seconds=None,
                         error="URLError")
            for name, credit in [
                ("epoch", "Epoch synthetic (CC BY 4.0): https://example.invalid/credit"),
                ("aider", "Aider synthetic (Apache-2.0): https://example.invalid/credit"),
                ("arena_agent", "Arena Agent synthetic (CC BY 4.0): https://example.invalid/credit"),
                ("arena_webdev", "Arena WebDev synthetic (CC BY 4.0): https://example.invalid/credit"),
                ("llm_stats", "LLM Stats synthetic, vendor-reported: https://example.invalid/credit"),
                ("hf_lightning", "NVIDIA synthetic, vendor-reported (OpenMDW-1.1): https://example.invalid/credit"),
            ]
        }
    return {
        "epoch": source("Epoch synthetic (CC BY 4.0): https://example.invalid/credit"),
        "aider": source("Aider synthetic (Apache-2.0): https://example.invalid/credit"),
        "arena_agent": source("Arena Agent synthetic (CC BY 4.0): https://example.invalid/credit"),
        "arena_webdev": source("Arena WebDev synthetic (CC BY 4.0): https://example.invalid/credit",
                               stale=True, fetched_at="2026-11-29T00:00:00+00:00", age_seconds=90000),
        "llm_stats": source("LLM Stats synthetic, vendor-reported: https://example.invalid/credit"),
        "hf_lightning": source("NVIDIA synthetic, vendor-reported (OpenMDW-1.1): https://example.invalid/credit"),
    }


COVERAGE_NOTE = (
    "Independent coding/agentic matches among eligible models: 1/2. Vendor-reported scores "
    "have only 5% weight and differing harnesses. Missing evidence uses the prior. When "
    "external scores tie, order uses real successful runs, then context, then ID; context/ID "
    "order is NOT evidence-based model quality. Models with only missing data or vendor "
    "reports have no independent coding-quality evidence. Artificial Analysis removed: no "
    "API, scraping or AA-derived metrics."
)


def summary_data(models, benchmark_sources, signal_errors=None, assignment_plan=None,
                 lane_plan=None, benchmark_mode="external benchmarks + real runs + metadata"):
    data = {
        "schema_version": 2,
        "ranking_method": "external-benchmarks-v2",
        "date": "2026-12-01",
        "created_at": "2026-12-01T00:00:00+00:00",
        "models": models,
        "free_models": sorted(r["model"] for r in models),
        "catalog_url": "https://example.invalid/catalog.json",
        "catalog_sha256": "0" * 64,
        "signal_errors": [] if signal_errors is None else signal_errors,
        "benchmark_sources": benchmark_sources,
        "exhausted_models": {},
        "benchmark_weights": dict(R.WEIGHTS),
        "missing_benchmark_prior": R.PRIOR,
        "model_inference_calls": 0,
        "coverage_note": COVERAGE_NOTE,
        "benchmark_mode": benchmark_mode,
        "concurrency": {"workers": 2, "platform": "synthetic",
                        "note": "Compatibility flag; no model inference workers are launched."},
        "assignment_plan": [] if assignment_plan is None else assignment_plan,
        "dry_run": [],
    }
    if lane_plan is not None:
        data["lane_plan"] = lane_plan
    return data


def plan(pairs):
    return [{"name": name, "tier": tier, "target": {"model": model}} for name, tier, model in pairs]


def lane_plan(actions, deferred, cap=2):
    return {"policy": {"global_free_cap": cap, "per_lane_cap": 2}, "lanes": [],
            "actions": actions, "deferred": deferred}


# --- score ----------------------------------------------------------------

def score_case(name, row):
    add(name, {"operation": "score", "row": row}, R.score(row))


score_case("score-no-real-runs", {
    "metadata": {"limit": {"context": 200000, "output": 32000}},
    "benchmark": {"quality": .75},
    "real_runs": {},
})
score_case("score-every-run-completed", {
    "metadata": {"limit": {"context": 0, "output": 0}},
    "benchmark": {"quality": .5},
    "real_runs": {"completed": 40, "failed_non_infra": 0},
})
score_case("score-mixed-non-infra-failures", {
    "metadata": {"limit": {"context": 0, "output": 0}},
    "benchmark": {"quality": .5},
    "real_runs": {"completed": 3, "failed_non_infra": 2, "infra": 99},
})
score_case("score-infra-runs-ignored", {
    "metadata": {"limit": {"context": 0, "output": 0}},
    "benchmark": {"quality": .5},
    "real_runs": {"infra": 99},
})
score_case("score-zero-counts-are-neutral", {
    "metadata": {"limit": {"context": 0, "output": 0}},
    "benchmark": {"quality": .5},
    "real_runs": {"completed": 0, "failed_non_infra": 0},
})
score_case("score-missing-quality-uses-prior", {
    "metadata": {"limit": {"context": 0, "output": 0}},
    "real_runs": {},
})
score_case("score-missing-benchmark-uses-prior", {
    "metadata": {"limit": {"context": 200000, "output": 32000}},
    "benchmark": {},
    "real_runs": {"completed": 6, "failed_non_infra": 2},
})
score_case("score-caps-context-and-output", {
    "metadata": {"limit": {"context": 2000000, "output": 320000}},
    "benchmark": {"quality": .25},
    "real_runs": {"completed": 1},
})
score_case("score-negative-limits-are-zero", {
    "metadata": {"limit": {"context": -500, "output": -1}},
    "benchmark": {"quality": .25},
    "real_runs": {"completed": 1},
})
score_case("score-partial-limit", {
    "metadata": {"limit": {"context": 100000}},
    "benchmark": {"quality": .5},
    "real_runs": {"completed": 1},
})
score_case("score-third-rounds", {
    "metadata": {"limit": {"context": 1, "output": 1}},
    "benchmark": {"quality": 1 / 3},
    "real_runs": {"completed": 1, "failed_non_infra": 2},
})

# --- evaluate -------------------------------------------------------------

def evaluate_case(name, model, meta, available=(), exhausted=()):
    request = {"operation": "evaluate", "model": model, "meta": meta,
               "available": list(available), "exhausted": list(exhausted),
               "zero_cost": SLOT.zero_cost(meta)}
    add(name, request, R.evaluate(model, meta, set(available), exhausted=set(exhausted)))


evaluate_case("evaluate-passing", "opencode/example-alpha", catalog_meta(),
              available=["opencode/example-alpha"])
evaluate_case("evaluate-paid", "opencode/example-alpha",
              catalog_meta(cost={"input": 1, "output": 1}),
              available=["opencode/example-alpha"])
evaluate_case("evaluate-unavailable", "opencode/example-alpha", catalog_meta())
evaluate_case("evaluate-deprecated", "opencode/example-alpha",
              catalog_meta(status="deprecated"), available=["opencode/example-alpha"])
evaluate_case("evaluate-retired", "opencode/example-alpha",
              catalog_meta(status="retired"), available=["opencode/example-alpha"])
evaluate_case("evaluate-no-tool-call", "opencode/example-alpha",
              catalog_meta(tool_call=False), available=["opencode/example-alpha"])
evaluate_case("evaluate-tool-call-not-boolean", "opencode/example-alpha",
              catalog_meta(tool_call="true"), available=["opencode/example-alpha"])
evaluate_case("evaluate-exhausted", "opencode/example-alpha", catalog_meta(),
              available=["opencode/example-alpha"], exhausted=["opencode/example-alpha"])

# --- task_models ----------------------------------------------------------

def task_case(name, task):
    add(name, {"operation": "task_models", "task": task}, sorted(R.task_models(task)))


task_case("task-models-usage-provider", {
    "usage": [{"model": "vendor/alpha"}, {"model": "beta", "provider": "acme"},
              {"model": "beta", "provider": "acme"}],
})
task_case("task-models-usage-without-provider", {"usage": [{"model": "gamma"}]})
task_case("task-models-empty", {})
task_case("task-models-fields", {"model": "delta", "model_id": "vendor/epsilon",
                                 "usage": [{"model": "vendor/epsilon"}, {"model": "zeta", "provider": "acme"}]})
task_case("task-models-empty-and-false-usage", {"usage": [], "model": "", "model_id": None})

# --- render_summary -------------------------------------------------------

MATCHED = {
    "epoch_mirrorcode": metric("epoch_mirrorcode", "matched", raw=88.5, percentile=.88),
    "vendor_deepswe": metric("vendor_deepswe", "matched", raw=72.0),
}
NO_ALIAS = {}

alpha = row("opencode/example-alpha", catalog_meta(), ["opencode/example-alpha"], [],
            benchmark(MATCHED), signals(4, 1, 2))
beta = row("opencode/example-beta", catalog_meta(), ["opencode/example-beta"], [],
           benchmark(NO_ALIAS, status="unmatched", identity=None), signals())
unavailable = row("opencode/example-gamma", catalog_meta(), [], [],
                  benchmark(MATCHED), signals())
add("render-summary-matched-missing-vendor",
    {"operation": "render_summary", "data": summary_data(
        [alpha, beta, unavailable], sources(),
        assignment_plan=plan([("lane-one", "core", "opencode/example-alpha"),
                              ("lane-two", "core", "opencode/example-beta")]))},
    R.render_summary(summary_data(
        [alpha, beta, unavailable], sources(),
        assignment_plan=plan([("lane-one", "core", "opencode/example-alpha"),
                              ("lane-two", "core", "opencode/example-beta")]))))

delta = row("opencode/example-delta",
            catalog_meta(tool_call=False, status="deprecated"),
            ["opencode/example-delta"], ["opencode/example-delta"],
            benchmark(NO_ALIAS, status="alias_missing", identity=None), signals(0, 0, 0))
epsilon = row("opencode/example-epsilon", catalog_meta(),
              ["opencode/example-epsilon"], ["opencode/example-epsilon"],
              benchmark(MATCHED), signals(1, 0, 0))
gate_data = summary_data(
    [alpha, delta, epsilon], sources(),
    signal_errors=[{"agent_id": "agent-3", "error": "history_cursor_unavailable"}],
    assignment_plan=plan([("lane-one", "core", "opencode/example-alpha")]))
add("render-summary-gate-reasons", {"operation": "render_summary", "data": gate_data},
    R.render_summary(gate_data))

down_data = summary_data(
    [row("opencode/example-alpha", catalog_meta(), ["opencode/example-alpha"], [],
         benchmark(NO_ALIAS, status="unmatched", identity=None), signals(2, 3, 0))],
    sources(live=False),
    benchmark_mode="ALL BENCHMARK SOURCES UNAVAILABLE: conservative prior + real runs + metadata only")
add("render-summary-all-sources-unavailable", {"operation": "render_summary", "data": down_data},
    R.render_summary(down_data))

no_plan_data = summary_data([alpha], sources(),
                            assignment_plan=plan([("lane-one", "core", "opencode/example-alpha")]))
add("render-summary-no-lane-plan", {"operation": "render_summary", "data": no_plan_data},
    R.render_summary(no_plan_data))

empty_plan_data = summary_data([alpha], sources(), lane_plan=lane_plan([], []))
add("render-summary-empty-lane-plan", {"operation": "render_summary", "data": empty_plan_data},
    R.render_summary(empty_plan_data))

populated_plan_data = summary_data(
    [alpha], sources(), lane_plan=lane_plan([
        {"action": "reassign", "issue": {"identifier": "EX-1", "id": "issue-1"},
         "from_id": "agent-1", "to_name": "lane-three", "to_id": None},
        {"action": "add", "lane": {"name": "lane-four", "model": "opencode/example-epsilon",
                                   "id": None, "rank": 4}},
        {"action": "update", "lane": {"name": "lane-five", "model": "opencode/example-delta",
                                      "id": "agent-5", "rank": 5}},
    ], [{"agent_id": "agent-9", "reason": "active_runs", "run_ids": ["run-1", "run-2"]},
        {"agent_id": "agent-7", "issue_id": "issue-7", "reason": "issue_open"}], cap=3))
add("render-summary-populated-lane-plan",
    {"operation": "render_summary", "data": populated_plan_data},
    R.render_summary(populated_plan_data))

deferred_plan_data = summary_data(
    [alpha], sources(),
    lane_plan=lane_plan([], [{"agent_id": "agent-5", "reason": "archive_fence_changed"}]))
add("render-summary-deferred-lane-plan",
    {"operation": "render_summary", "data": deferred_plan_data},
    R.render_summary(deferred_plan_data))

# --- write ----------------------------------------------------------------

for name, request, expected in CASES:
    (OUT / f"{name}.input.json").write_text(
        json.dumps(request, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (OUT / f"{name}.expected.json").write_text(
        json.dumps(expected, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(f"wrote {len(CASES)} fixture pairs to {OUT}")
