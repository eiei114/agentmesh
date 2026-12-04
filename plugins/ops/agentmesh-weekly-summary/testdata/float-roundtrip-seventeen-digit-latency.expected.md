# AgentMesh dogfood weekly — None

Secret-free summary generated from feedback-events AgentMesh observations.

## Pin / authority

- authority_mode: `python`
- current_tag: `v0.2.0-dev.1`
- previous_tag: `(none)`
- live_only: `True`

## Run metrics

- run_count: **2**
- match_count: 2
- mismatch_count: 0
- success_rate: 1.0
- parity_rate: 1.0
- latency p50/p95 ms: 0.11538461538461539 / 0.11538461538461539

### Event kinds

- `agentmesh_shadow_match`: 2

### Failure codes

- (none)

## Shadow evidence gate (G3 prerequisites)

- qualified: **False**
- evidence_scope: `current_pin` / `v0.2.0-dev.1` (2 events)
- note: Never mark time/evidence gates complete from fixture data alone. live_only filtering excludes run_source=fixture and synthetic=true.

| Check | Observed | Threshold | Pass |
|---|---:|---:|---|
| calendar_days | 1 | >= 7 | False |
| live_shadow_runs | 2 | >= 100 | False |
| non_empty_snapshots | 2 | >= 20 | False |
| unexplained_mismatches | 0 | <= 0 | True |
| p95_latency_ms | 0.11538461538461539 | <= 2000 | True |

## Canary / cutover

- not_started: Wave 5+; requires live Multica mutation approvals
