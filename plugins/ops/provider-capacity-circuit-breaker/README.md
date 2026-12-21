# Provider capacity circuit breaker

This crate ports the deterministic core of
`provider_capacity_circuit_breaker_common.py`: the in-memory state machine that
counts consecutive provider-capacity failures per agent/model lane, opens a
cooldown circuit, evaluates fallback reroutes and resets on success. Python
remains authoritative until a separate owner decision switches the controller.

Ported: the constants (`STATE_REL_PATH`, `SCHEMA_VERSION`,
`CONSECUTIVE_FAILURE_THRESHOLD`, `DEFAULT_COOLDOWN_MINUTES`,
`QUOTA_COOLDOWN_MINUTES`, `CIRCUIT_FAILURE_CODES`, `TERMINAL_RUN_STATUSES` and
the seven-entry `FALLBACK_BY_AGENT`), `state_path`, `empty_state`, `lane_key`,
`cooldown_minutes_for`, `fallback_for_agent`, `circuit_status`,
`record_lane_failure`, `record_lane_success`, `evaluate_lane_admission`,
`evaluate_fallback_reroute`, `mark_fallback_used`, `apply_failure_observation`,
`apply_success_observation`, `suggest_route_with_circuit_breaker` and
`observe_route_with_circuit_breaker`.

Not ported: `load_state`, `save_state`, `reconcile_provider_capacity_in_progress`
and `main`. The crate reads no file, runs no Multica or git command and makes no
network call; state persistence and failure-observation extraction stay in the
vault. Lane names use `normalize_runtime_lane` from
`agentmesh-ops-schedule-collision`.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string naming the
Python function, and the Python keyword arguments as fields:

| Operation | Request fields | Result |
| --- | --- | --- |
| `state_path` | `vault_root` | the state file path, `/`-separated |
| `empty_state` | | the empty state document |
| `lane_key` | `agent_name`, `model_provider`, `model_name` (all optional) | the lane key |
| `cooldown_minutes_for` | `failure_code` | minutes |
| `fallback_for_agent` | `agent_name`, `failure_code` (optional, ignored) | `[agent or null, reroute reason]` |
| `circuit_status` | `record` (object or null), `now` | the status document |
| `evaluate_lane_admission` | `state`, `lane`, `now` | the admission document |
| `evaluate_fallback_reroute` | `state`, `source_lane`, `source_agent`, `target_agent`, `target_lane`, `now`, `failure_code` | the reroute decision |
| `suggest_route_with_circuit_breaker` | `state`, `suggested_agent`, `model_provider`, `model_name`, `now`, `failure_code` | the route; reads only |
| `observe_route_with_circuit_breaker` | same | the route, plus `state_after_fallback` only when rerouted; works on a copy |
| `record_lane_failure` | `state`, `lane`, `failure_code`, `now`, `agent_name`, `model_provider`, `model_name` | `{"state", "result"}` |
| `record_lane_success` | `state`, `lane`, `now` | `{"state", "result"}` |
| `mark_fallback_used` | `state`, `source_lane`, `target_lane`, `now`, `reroute_reason` | `{"state", "result"}` |
| `apply_failure_observation` | `state`, `observation` (`failure_code`, `model_provider`, `model_name`), `agent_name`, `now` | `{"state", "result"}` |
| `apply_success_observation` | `state`, `agent_name`, `model_provider`, `model_name`, `now` | `{"state", "result"}` |

Functions that mutate `state` in place in Python return the updated `state`
together with the Python return value as `result`. The input state is never
changed.

A request that is not an object, has an unknown `op`, or has a missing or
mistyped field returns `{"error": {"kind": "invalid_request", ...}}`. Stored
state Python would raise on (a `lanes` value that is not an object, a count
`int()` rejects) returns `kind: "failed"`.

## Policy

- A circuit-coded failure (`provider_capacity`, `pi_boot`) counts only when the
  previous `last_failure_code` is also circuit-coded; otherwise the count
  restarts at 1. Any other code only records `last_non_circuit_failure_*`.
- The circuit opens at 2 consecutive failures, for 180 minutes after
  `provider_capacity` and 60 otherwise.
- A reroute is refused in this order: `no_automatic_fallback`,
  `fallback_already_used`, `fallback_target_lane_circuit_open`,
  `same_lane_reroute_forbidden`, `circuit_not_open`.
- An expired circuit reads as `circuit_open: false`; the stored record is left
  unchanged.

## Timestamps

`now` and stored timestamps follow the vault's `_parse_dt`: `fromisoformat`
after every `Z` becomes `+00:00`, a naive value is JST, and the result is
converted to JST. An invalid, empty or out-of-range value reads as `null`
(`now` itself must be valid). Output timestamps use Python's `isoformat()` in
JST, for example `2026-07-14T12:00:00+09:00`.

Parity fixtures and the command that regenerates them are in
`testdata/README.md`.
