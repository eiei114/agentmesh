# AgentMesh dogfood weekly — None

Secret-free summary generated from feedback-events AgentMesh observations.

## Pin / authority

- authority_mode: `python`
- current_tag: `v0.2.0-dev.1`
- previous_tag: `(none)`
- live_only: `True`

## Run metrics

- run_count: **100**
- match_count: 100
- mismatch_count: 0
- success_rate: 1.0
- parity_rate: 1.0
- latency p50/p95 ms: 107.0 / 114.0

### Event kinds

- `agentmesh_shadow_match`: 100

### Failure codes

- (none)

## Shadow evidence gate (G3 prerequisites)

- qualified: **True**
- evidence_scope: `current_pin` / `v0.2.0-dev.1` (100 events)
- note: Never mark time/evidence gates complete from fixture data alone. live_only filtering excludes run_source=fixture and synthetic=true.

| Check | Observed | Threshold | Pass |
|---|---:|---:|---|
| calendar_days | 7 | >= 7 | True |
| live_shadow_runs | 100 | >= 100 | True |
| non_empty_snapshots | 100 | >= 20 | True |
| unexplained_mismatches | 0 | <= 0 | True |
| p95_latency_ms | 114.0 | <= 2000 | True |

## Canary / cutover

- not_started: Wave 5+; requires live Multica mutation approvals
