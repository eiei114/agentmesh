# Provider capacity circuit breaker parity fixtures

The expected files are generated from the vault's
`provider_capacity_circuit_breaker_common.py`. Each `<name>.input.json` is a
stdio request with an `op` field; the generator calls the matching Python
function directly and writes `<name>.expected.json`. It never runs a Multica
command, never runs the vault's `mise` pin, never reads or writes the vault
state file and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/provider-capacity-circuit-breaker/testdata/generate_expected.py
```

The generator imports the module from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`
(with the vault's `scripts/` directory on the path for its imports); pass a
path as the first argument to read it from elsewhere. Every input is a
synthetic request: lane names, agents and timestamps are made up, and no real
issue id or agent run payload appears.

`now` is parsed by the module's own `_parse_dt`, `apply_failure_observation`
receives a plain object with `failure_code`, `model_provider` and `model_name`,
`state_path` is compared as `Path.as_posix()`, and every mutating function
returns `{"state", "result"}`. The generator fails if
`observe_route_with_circuit_breaker` mutates its input state.

The input files are committed; only the expected files are regenerated.

## Reused vault cases

| Vault test | Fixtures |
| --- | --- |
| `test_lane_key_normalizes_agent_and_model` | `lane-key-normalizes-agent-and-model` |
| `test_cooldown_opens_after_consecutive_provider_capacity_failures` | `failure-first-provider-capacity`, `failure-second-provider-capacity-opens-180-minutes` |
| `test_fallback_success_when_circuit_open` | `reroute-allowed-when-circuit-open` |
| `test_fallback_failure_when_already_used` | `reroute-fallback-already-used`, `mark-fallback-used-on-open-lane` |
| `test_cursor_composer_capacity_requires_human_recovery` | `reroute-cursor-composer-no-automatic-fallback`, `suggest-route-cursor-composer-blocked` |
| `test_reset_after_successful_run` | `success-resets-open-circuit-and-fallback` |
| `test_suggest_route_with_circuit_breaker_reroutes_open_lane` | `suggest-route-reroutes-open-lane` (the unchanged input state is also checked by the observe fixtures) |
| `test_reconcile_provider_capacity_in_progress` | out of scope: it needs `observe_autopilot_failure`, which stays in the vault; its input shape is only a reference |

## Additional fixtures

- Cooldowns: `failure-second-pi-boot-opens-60-minutes`,
  `failure-pi-boot-then-provider-capacity-uses-180-minutes`,
  `failure-provider-capacity-then-pi-boot-uses-60-minutes`,
  `failure-third-failure-while-open-extends-expiry` and the
  `cooldown-*` fixtures.
- Non-circuit codes and the threshold count: `failure-non-circuit-*`,
  `failure-previous-non-circuit-last-code-resets-to-one` and
  `failure-no-previous-code-ignores-stale-count`.
- Expiry boundary and timestamps: `status-expiry-equal-now-is-closed`,
  `status-expiry-one-microsecond-ahead-is-open`, the `Z`, naive, offset,
  microsecond, date-only, space-separator, invalid, empty, impossible-date,
  hour-24, beyond-`datetime.max` and numeric expiries under `status-*`, plus
  `failure-naive-now-is-jst`, `failure-z-now-is-converted-to-jst` and
  `failure-microsecond-now-keeps-fraction`.
- Every `FALLBACK_BY_AGENT` entry and the substring and default fallbacks:
  `fallback-*` and `reroute-map-*`.
- Reroute order and overrides: `reroute-*` covers each refusal reason, which
  check wins when several apply, explicit target agent and lane overrides, and
  that the failure code is ignored.
- Observations and routing: `apply-*-observation-*`, and the `suggest-route-*` /
  `observe-route-*` pairs, where the observe fixtures also assert that the input
  state is not mutated and that `state_after_fallback` appears only on a reroute.
