# AgentMesh dogfood weekly — None

Secret-free summary generated from feedback-events AgentMesh observations.

## Pin / authority

- authority_mode: `python`
- current_tag: `v0.2.0-dev.1`
- previous_tag: `(none)`
- live_only: `True`

## Run metrics

- run_count: **3**
- match_count: 2
- mismatch_count: 1
- success_rate: 0.6666666666666666
- parity_rate: 0.6666666666666666
- latency p50/p95 ms: 10.0 / 10.0

### Event kinds

- `agentmesh_shadow_match`: 2
- `agentmesh_shadow_mismatch`: 1

### Failure codes

- `shadow_mismatch`: 1

## Shadow evidence gate (G3 prerequisites)

- qualified: **False**
- evidence_scope: `current_pin` / `v0.2.0-dev.1` (0 events)
- note: Never mark time/evidence gates complete from fixture data alone. live_only filtering excludes run_source=fixture and synthetic=true.

| Check | Observed | Threshold | Pass |
|---|---:|---:|---|
| calendar_days | 0 | >= 7 | False |
| live_shadow_runs | 0 | >= 100 | False |
| non_empty_snapshots | 0 | >= 20 | False |
| unexplained_mismatches | 0 | <= 0 | True |
| p95_latency_ms | None | <= 2000 | False |

## Canary / cutover

- not_started: Wave 5+; requires live Multica mutation approvals
