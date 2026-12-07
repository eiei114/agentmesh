"""Generate synthetic requests and expected results using the actual Python slice."""

import argparse
import ast
import importlib.util
import json
from datetime import datetime, timedelta, timezone
from pathlib import Path

# The functions the crate ports, and the module constants they read. Everything
# else in free_model_slot.py stays in the controller.
NAMES = {
    "zero_cost", "passing", "ranking_key", "winners",
    "free_runtime_id", "free_profile", "assignment", "active_exhausted",
}
CONSTANTS = {"SPREAD", "EXHAUSTION_TTL", "FREE_RUNTIME", "MAC_IOS_FREE_RUNTIME"}
# Requests carry the Python argument, not the whole function signature.
FIELDS = dict(zero_cost="meta", passing="row", ranking_key="row")

NOW = datetime(2026, 11, 17, 14, tzinfo=timezone.utc)
LUNA = dict(runtime_id="synthetic-strong-runtime", model="synthetic/strong",
            thinking_level="medium", custom_args=["--no-session", "-e", "synthetic"])
MAC_LUNA = dict(LUNA, runtime_id="synthetic-mac-strong-runtime")


def lane_health(source):
    """Load the real lane_health.parse the exhaustion filter calls."""
    path = source.parent / "lane_health.py"
    spec = importlib.util.spec_from_file_location("lane_health", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def oracle(path):
    # Compile just the ported function definitions and their constants. No
    # controller modules, registries, runtime state, or credentials are loaded.
    source = ast.parse(path.read_text(encoding="utf-8-sig"))
    body = [node for node in source.body
            if (isinstance(node, ast.FunctionDef) and node.name in NAMES)
            or (isinstance(node, ast.Assign)
                and any(isinstance(t, ast.Name) and t.id in CONSTANTS for t in node.targets))]
    if {node.name for node in body if isinstance(node, ast.FunctionDef)} != NAMES:
        raise ValueError("missing Python free-model-slot functions")
    scope = {"timedelta": timedelta, "lane_health": lane_health(path)}
    exec(compile(ast.Module(body=body, type_ignores=[]), str(path), "exec"), scope)
    return scope


def ranking_requests():
    for name, meta in {
        "missing-cost": {},
        "null-cost": {"cost": None},
        "empty-cost": {"cost": {}},
        "missing-input": {"cost": {"output": 0}},
        "missing-output": {"cost": {"input": 0}},
        "zero": {"cost": {"input": 0, "output": 0}},
        "float-and-cache-zero": {"cost": {"input": -0.0, "output": 0.0, "cache": 0}},
        "paid-output": {"cost": {"input": 0, "output": 0.01}},
        "paid-cache": {"cost": {"input": 0, "output": 0, "cache_read": 1}},
        "false-input": {"cost": {"input": False, "output": 0}},
        "false-extra": {"cost": {"input": 0, "output": 0, "cache": False}},
        "string-zero": {"cost": {"input": 0, "output": "0"}},
        "tiers": {"cost": {"input": 0, "output": 0, "tiers": [{}]}},
        "context-tier": {"cost": {"input": 0, "output": 0, "context_over_128k": {"input": 2}}},
    }.items():
        yield f"cost-{name}", dict(op="zero_cost", meta=meta)

    common = dict(free=True, available=True, not_deprecated=True)
    external = dict(common, tool_metadata=True, not_exhausted=True)
    legacy = dict(common, smoke=True, tools=True)
    passed = [{"passed": True}, {"passed": True}]
    v1, v2 = "external-benchmarks-v1", "external-benchmarks-v2"
    for version in (v1, v2):
        suffix = version[-2:]
        for name, gates in {
            "exact": external,
            "extra": dict(external, smoke=True),
            "legacy-shape": legacy,
            "missing": {k: v for k, v in external.items() if k != "not_exhausted"},
            "numeric-true": dict(external, free=1, available=1.0),
            "float-below-one": dict(external, free=0.9999999999999999),
            "string-true": dict(external, tool_metadata="true"),
            **{f"false-{key}": dict(external, **{key: False}) for key in external},
        }.items():
            yield f"passing-{suffix}-{name}", dict(op="passing", row=dict(
                ranking_method=version, gates=gates, evals=[{"passed": False}]))

    for name, row in {
        "exact": dict(gates=legacy, evals=passed),
        "unknown-method": dict(gates=legacy, evals=passed, ranking_method="synthetic"),
        "external-shape": dict(gates=external, evals=passed),
        "extra-gate": dict(gates=dict(legacy, not_exhausted=True), evals=passed),
        "missing-evals": dict(gates=legacy),
        "only-one-eval": dict(gates=legacy, evals=passed[:1]),
        "failed-second-eval": dict(gates=legacy, evals=[passed[0], {"passed": False}]),
        "failed-third-eval": dict(gates=legacy, evals=[*passed, {}]),
        "truthy-passes": dict(gates=legacy, evals=[{"passed": "yes"}, {"passed": 1}]),
        **{f"false-{key}": dict(gates=dict(legacy, **{key: False}), evals=passed)
           for key in legacy},
    }.items():
        yield f"passing-legacy-{name}", dict(op="passing", row=row)

    def row_v2(name, quality, completions, context, score):
        return dict(model=f"synthetic/{name}", ranking_method=v2, gates=external,
                    benchmark={"quality": quality}, real_runs={"completed": completions},
                    metadata={"limit": {"context": context}}, score=score)

    # Score opposes the v2 keys, and the large contexts are well past typical caps.
    tied = row_v2("a-id", .8, 2, 9007199254740993, 2)
    rows_v2 = [
        row_v2("z-id", .8, 2, 9007199254740993, 100),
        row_v2("a-context-loser", .8, 2, 9007199254740992.0, 99),
        row_v2("a-completions-loser", .8, 1, 9999999999999999, 98),
        row_v2("a-quality-loser", .7, 100, 9999999999999999, 97),
        dict(tied, marker="first"),
        row_v2("z-quality-winner", .9, 0, 0, 0),
        dict(tied, marker="second", score=999),
        dict(ranking_method=v2, gates=dict(external, not_exhausted=False)),
    ]
    yield "winners-v2", dict(op="winners", models=rows_v2)
    yield "winners-v2-adjacent-quality", dict(op="winners", models=[
        row_v2("a", 0.9999999999999999, 0, 0, 0),
        row_v2("z", 1.0, 0, 0, 0),
    ])
    yield "key-v2", dict(op="ranking_key", row=tied)
    defaults = dict(model="synthetic/default", ranking_method=v2, gates=external)
    yield "key-v2-defaults", dict(op="ranking_key", row=defaults)
    yield "winners-v2-defaults", dict(op="winners", models=[
        row_v2("zero-quality", 0, 100, 100, 100),
        defaults,
        row_v2("with-evidence", .25, 1, 0, 0),
    ])

    old = dict(model="synthetic/c", score=20, gates=legacy, evals=passed)
    historical = dict(model="synthetic/b", ranking_method=v1, score=20, gates=external,
                      benchmark={"quality": .99}, real_runs={"completed": 999})
    yield "key-v1-score", dict(op="ranking_key", row=historical)
    yield "key-legacy-score", dict(op="ranking_key", row=old)
    yield "winners-mixed", dict(op="winners", models=[
        defaults, old, historical, dict(old, model="synthetic/a", score=3),
        dict(old, model="synthetic/high", score=21), dict(old, score=99, evals=passed[:1]),
    ])
    yield "winners-empty", dict(op="winners", models=[])
    yield "winners-all-rejected", dict(op="winners", models=[{}, dict(gates=external)])


def planning_requests():
    """Assignment and exhaustion cases adapted from test-free-model-slot.py."""
    legacy = dict(free=True, available=True, not_deprecated=True, smoke=True, tools=True)

    def row(model, score=99, **extra):
        return dict(model=f"synthetic/{model}", score=score, gates=dict(legacy),
                    evals=[{"passed": True}, {"passed": True}], **extra)

    def ranking(*models):
        return {"created_at": NOW.isoformat(),
                "models": [row(name, 99 - index) for index, name in enumerate(models)]}

    def slot(count, core=2):
        return {"agents": [
            dict(id=f"agent-{index}", name=f"Agent {index}",
                 tier="core" if index < core else "routine",
                 luna_fallback=dict(LUNA))
            for index in range(count)
        ]}

    def agents_of(*tiers):
        return {"agents": [
            dict(id=f"agent-{index}", name=f"Agent {index}", tier=tier,
                 luna_fallback=dict(LUNA)) for index, tier in enumerate(tiers)
        ]}

    # Round-robin over the top SPREAD passing models, core agents first.
    yield "assignment-spread-and-core", dict(op="assignment", slot=slot(8),
                                             ranking=ranking("a", "b", "c"))
    yield "assignment-spread-cap", dict(
        op="assignment", slot=slot(12), ranking=ranking(*[f"m{index:02d}" for index in range(10)]))
    yield "assignment-empty-slot", dict(op="assignment", slot={"agents": []},
                                        ranking=ranking("a"))

    # luna_pinned keeps the review gate and never consumes a round-robin rank.
    yield "assignment-luna-pinned", dict(
        op="assignment", slot=agents_of("luna_pinned", "core", "routine"),
        ranking=ranking("a", "b", "c"))

    # No passing model restores each agent's exact Luna fallback.
    rejected = dict(legacy, tools=False)
    yield "assignment-no-winner-restores-luna", dict(
        op="assignment", slot=slot(8),
        ranking={"created_at": NOW.isoformat(),
                 "models": [dict(row("a"), gates=dict(rejected)), dict(row("b"), gates=dict(rejected))]})

    # An excluded model leaves the top list before SPREAD is applied.
    yield "assignment-exclude-model", dict(op="assignment", slot=slot(6),
                                           ranking=ranking("a", "b", "c"), exclude=["synthetic/a"])
    yield "assignment-excluded-all-restores-luna", dict(op="assignment", slot=slot(4),
                                                        ranking=ranking("a", "b"),
                                                        exclude=["synthetic/a", "synthetic/b"])

    # The iOS-constrained agent keeps the Mac runtime on both targets.
    ios = dict(id="agent-ios", name="Agent ios", tier="core", luna_fallback=dict(MAC_LUNA),
               runtime_constraint="mac-mini-ios")
    yield "assignment-ios-free-runtime", dict(op="assignment", slot={"agents": [ios]},
                                              ranking=ranking("a", "b", "c"))
    yield "assignment-ios-restores-luna", dict(op="assignment", slot={"agents": [ios]},
                                               ranking={"models": []})

    # One model's usage cap moves every agent on that model at once: the model
    # itself leaves the top list, so no agent is assigned to it. The exclude
    # list is what active_exhausted answers for a one-hour-old stamp.
    yield "assignment-exhaustion-moves-whole-model", dict(
        op="assignment", slot=slot(8), ranking=ranking("a", "b", "c"),
        exclude=["synthetic/a"])

    # free_runtime_id / free_profile are the pure helpers assignment relies on.
    for name, agent in {
        "pi": None,
        "empty-agent": {},
        "mac-ios": {"runtime_constraint": "mac-mini-ios"},
        "null-constraint": {"runtime_constraint": None},
        "other-constraint": {"runtime_constraint": "windows"},
    }.items():
        request = dict(op="free_runtime_id")
        if agent is not None:
            request["agent"] = agent
        yield f"free-runtime-id-{name}", request
    yield "free-profile-default", dict(op="free_profile", model="synthetic/a")
    yield "free-profile-mac-ios", dict(
        op="free_profile", model="synthetic/a",
        agent={"id": "agent-ios", "runtime_constraint": "mac-mini-ios", "tier": "core"})
    yield "free-profile-null-agent", dict(op="free_profile", model="synthetic/a", agent=None)

    # Shared 24h exhaustion TTL: only a readable, younger stamp stays active.
    def ago(**delta):
        return (NOW - timedelta(**delta)).isoformat()

    yield "active-exhausted-mixed", dict(op="active_exhausted", now=NOW.isoformat(), state={
        "exhausted_models": {
            "synthetic/recent": ago(hours=1),
            "synthetic/nearly-old": (NOW - timedelta(hours=24) + timedelta(seconds=1)).isoformat(),
            "synthetic/expired": ago(hours=25),
            "synthetic/future": (NOW + timedelta(hours=1)).isoformat(),
            "synthetic/unreadable": "not-a-time",
            "synthetic/null": None,
            "synthetic/offset": (NOW - timedelta(hours=2)).astimezone(
                timezone(timedelta(hours=9))).isoformat(),
        }})
    yield "active-exhausted-boundary-ttl", dict(op="active_exhausted", now=NOW.isoformat(), state={
        "exhausted_models": {"synthetic/boundary": (NOW - timedelta(hours=24)).isoformat()}})
    yield "active-exhausted-missing-state", dict(op="active_exhausted", now=NOW.isoformat(), state={})
    yield "active-exhausted-null-state", dict(
        op="active_exhausted", now=NOW.isoformat(), state={"exhausted_models": None})
    yield "active-exhausted-empty-models", dict(
        op="active_exhausted", now=NOW.isoformat(), state={"exhausted_models": {}})


def requests():
    yield from ranking_requests()
    yield from planning_requests()


def expected(functions, request):
    op = request["op"]
    if op in FIELDS:
        return functions[op](request[FIELDS[op]])
    if op == "winners":
        return functions[op](request)
    if op == "free_runtime_id":
        return functions[op](request.get("agent"))
    if op == "free_profile":
        return functions[op](request["model"], request.get("agent"))
    if op == "assignment":
        return functions[op](request["slot"], request["ranking"], request.get("exclude", ()))
    if op == "active_exhausted":
        return functions[op](request["state"], functions["lane_health"].parse(request["now"]))
    raise ValueError(f"unknown op {op}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="path to free_model_slot.py")
    args = parser.parse_args()
    functions = oracle(args.source)
    fixtures = Path(__file__).resolve().parent
    for name, request in requests():
        input_json = json.dumps(request, indent=2, allow_nan=False) + "\n"
        (fixtures / f"{name}.input.json").write_text(input_json, encoding="utf-8", newline="\n")
        request = json.loads(input_json)
        result = expected(functions, request)
        (fixtures / f"{name}.expected.json").write_text(
            json.dumps(result, indent=2, allow_nan=False) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
