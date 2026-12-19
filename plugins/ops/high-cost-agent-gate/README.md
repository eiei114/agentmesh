# High-cost agent gate

Port of the vault's `high_cost_agent_gate.py`: the deterministic admission guard
for expensive Multica work agents. It is offline and read-only: it reads no
file, clock, process or network and makes no Multica call. Python stays the
authority; this crate exists for shadow comparison before any cutover decision.

The stdio binary (`agentmesh_ops_kit::run_stdio`) reads one JSON object with an
`op` and writes the result directly.

| `op` | Request fields | Result |
| --- | --- | --- |
| `validate_policy` | `policy` | The policy when valid; `failed` with the Python message otherwise. |
| `evaluate_high_cost_admission` | `issue`, `suggested_agent`, `runs`, `policy`, optional `agent_name_by_id`, optional `now` (RFC 3339) | `{applicable, admitted, requested_agent, suggested_agent, ...}` with the denial `reason`. |
| `guard_route_hint` | `issue`, `runs`, `route_hint`, `policy`, optional `agent_name_by_id`, optional `now` | The route hint with `high_cost_admission`; a denied route falls back to the first fallback agent and sets `route_reason` and `high_cost_admission_blocked`. |

A policy that fails validation is an error (`failed`), never an admitted
result. A malformed request or an unknown `op` is `invalid_request`. The
vault wrapper loads the policy file and passes the parsed `policy`; the crate
reuses `metadata`, `parse_dt`, `run_failure_evidence` and
`classify_failure_code` from the shipped autopilot crates. Python-to-Rust type
differences are listed in the crate docs of `src/lib.rs`.

```sh
cargo test -p agentmesh-ops-high-cost-agent-gate
```

Fixtures and the command that regenerates them are in `testdata/README.md`.
