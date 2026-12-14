# Controller recipe result projection

This crate ports the compact result projection of the `workflow-audit` recipe
in the vault's `run-controller-recipe.py`.

`workflow_audit` combines three already-collected audit reports — stalled work,
workflow health and execution-lane health — and reduces them to counts, finding
codes and a lane blocker. The findings and log bodies themselves never reach
the result. The caller supplies those three payloads plus the two values that
Python obtains from `ctx.record("stalled-work-audit", ...)` and
`ctx.record("workflow-health-audit", ...)`.

The port covers that reduction only. It does not invoke the recipe entry
point, run a collector or audit script, call the Multica CLI, use git or the
network, or read or write files. The result keeps Python's `result()` defaults:
`schema_version` 1, `ok` true, `needs_ai` false, plus `reason` `completed`.

The stdio process reads one JSON object and writes one JSON response. Example:

```json
{
  "stalled": {
    "count": 2,
    "applied_comments": [{ "issue": "fixture-issue-a" }],
    "applied_status_reconciliation": [],
    "applied_reroutes": [{ "issue": "fixture-issue-b" }, { "issue": "fixture-issue-c" }]
  },
  "health": { "findings": [{ "code": "main_ci_failed" }, { "kind": "daily_autopilot_failed" }] },
  "lane": { "alert": true, "lane_blocker": { "lane": "fixture-lane", "issue_count": 1 } },
  "metrics_records": [{ "applied": false }, { "applied": true }]
}
```

Projection rules that follow Python:

- `stalled_count` is `stalled.get("count", 0)`, verbatim.
- `applied_comments`, `applied_reconciliation` and `applied_reroutes` are
  `len(report.get(field) or [])`; the report's `applied_status_reconciliation`
  list feeds the shorter `applied_reconciliation` result key.
- `finding_codes` is `finding.get("code") or finding.get("kind")` per finding,
  so an empty or missing code falls back to `kind` and both missing yields
  `null`.
- `execution_lane_alert` is Python truthiness of `lane.alert`;
  `execution_lane_blocker` is `lane.get("lane_blocker") or {}`.

Known bounds: reports must be objects, `metrics_records` must hold exactly two
values, and a truthy action list or `findings` value of another shape is
reported as `invalid_request` where Python would instead fall into its
`invalid_state` payload. See `testdata/README.md` for the fixture generation
command and coverage.
