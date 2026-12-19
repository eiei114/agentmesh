# High-cost agent gate parity fixtures

The expected files are generated from the vault's `high_cost_agent_gate.py`.
Each `<name>.input.json` is a stdio request with an `op` field
(`validate_policy`, `evaluate_high_cost_admission` or `guard_route_hint`); the
generator calls the matching Python function directly and writes
`<name>.expected.json`. It reads no policy file (`load_policy` stays in the
vault wrapper), runs no controller and calls neither Multica nor git.

From the repository root:

```sh
python plugins/ops/high-cost-agent-gate/testdata/generate_expected.py
```

The generator imports `high_cost_agent_gate.py` (and its sibling
`autopilot_common.py`) from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. Run it twice and the
files are byte-identical.

How each op is produced:

- `validate_policy` -> `validate_policy(policy)`; a valid policy is echoed back,
  a `HighCostPolicyError` becomes `{"error": {"kind": "failed", "message": ...}}`.
- `evaluate_high_cost_admission` -> `evaluate_high_cost_admission(issue,
  suggested_agent, runs, policy=..., agent_name_by_id=..., now=...)`.
- `guard_route_hint` -> `guard_route_hint(issue, runs, route_hint, policy=...,
  agent_name_by_id=..., now=...)`.
- `now` is turned into a datetime with the vault's own `parse_dt`, as the
  wrapper does; an absent or unparseable `now` is `None`.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: `SYN-900`, `issue-id-1`, invented run and
agent IDs and an inline policy. No real vault path, secret or Multica ID
appears. Every timestamp carries an explicit offset because Python reads a
naive timestamp in the host's zone and the port reads it as UTC.

## Reused vault cases

| Vault test (`test_high_cost_agent_gate.py`) | Fixtures |
| --- | --- |
| `test_missing_or_invalid_policy_fails_closed` | `validate-err-agents-empty`, `validate-err-required-empty-for-after-cheaper` (the missing-file branch is `load_policy`, which stays in the wrapper) |
| `test_unapproved_high_cost_route_falls_back` | `guard-python-unapproved-falls-back` |
| `test_explicit_override_requires_exact_issue_scope` | `evaluate-override-admitted`, `evaluate-override-scope-mismatch` |
| `test_both_cheaper_failures_require_verified_terminal_run_ids` | `evaluate-cheaper-admitted-python-case-verified-runs`, `evaluate-cheaper-run-unverified-python-case` |
| `test_cheaper_failure_evidence_requires_distinct_verified_agent_runs` | `evaluate-cheaper-run-reused-python-case` |
| `test_cheaper_failure_rejects_wrong_agent_code_and_cancelled_run` | `evaluate-cheaper-identity-python-case`, `evaluate-cheaper-code-python-case`, `evaluate-cheaper-cancelled-ignored-python-case` |

The `prepare-todo-run.py` integration cases are out of this slice.

## Additional fixtures

- `validate-*`: every error message, plus a valid policy with an empty
  `required_failed_agents`, `schema_version` as `true` and `1.0`, and two agents.
  A high-cost agent with no fallback is `validate-err-fallback-empty-no-fallback-agent`:
  the policy fails closed, so no admission result with a null fallback exists.
- `evaluate-*`: non-high-cost pass-through (including null, blank and padded
  agent names), missing and disallowed modes, `evaluate-override-*` (every
  reason, scope matching `id` instead of `identifier`, expiry equal to `now`, a
  future expiry, an unparseable expiry, offsets, packed and enveloped metadata),
  and `evaluate-cheaper-*` (every reason, a reused agent ID, run-agent mismatch,
  missing evidence keys, `failed`/`error`/uppercase statuses accepted and
  `cancelled` ignored, `run.agent.id` nesting, and failure codes taken from
  `run.failure_code`, `run.error_code`, `run.result.*` and the classifier's
  evidence text).
- `guard-*`: high-cost alternatives filtered, dedupe order when a fallback is
  already an alternative, two fallbacks, an admitted route keeping
  `route_reason`, a missing or null `alternative_agents`, and invalid policies.
- `explicit_override_mode_missing` and `cheaper_failure_mode_missing` cannot be
  produced by either public op (the caller reaches those checks only when the
  mode already matches), so they have no fixture.

Requests outside the input shape (see `tests/parity.rs`) have no Python output
document and therefore no fixture.
