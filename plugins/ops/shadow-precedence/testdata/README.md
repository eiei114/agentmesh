# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash (or run the two commands on their own lines in PowerShell):

```bash
python plugins/ops/shadow-precedence/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/agentmesh_shadow_precedence.py"
cargo test -p agentmesh-ops-shadow-precedence --test parity
```

The generator imports only `agentmesh_shadow_precedence.py` (by path, with
`importlib`, so no controller, selector, ledger writer or Multica call runs) and
writes one `.input.json`/`.expected.json` pair per case. Every expected file is
the module's own return value for the matching call: a `classify_shadow_outcome`
request becomes that function's keyword arguments, a
`resolve_apply_candidate_set` request becomes its `payload`. A Rust decision
that differs from Python therefore fails the suite instead of quietly agreeing
with a hand-written expectation.

Inputs are synthetic: `AM-nnn` identifier keys, `iss-amnnn` issue ids and the
`synthetic-hash-a`/`synthetic-hash-b` snapshot hashes. No real snapshot hash, no
real issue id and no agent name appears in a fixture.

## Cases reused from `test_agentmesh_precedence_ledger.py`

| Python test | Case here |
| --- | --- |
| `test_match_keeps_python_apply_under_python_authority` | `match-keeps-python-apply` |
| `test_mismatch_falls_back_to_python_never_agentmesh` | `mismatch-falls-back-to-python` |
| `test_snapshot_identity_skips_compare` | `snapshot-identity-skips-compare` |
| `test_agentmesh_selector_failure_nonblocking_for_python` | `selector-failure-nonblocking-for-python` |
| `test_canary_mismatch_uses_python_fallback_event` | `canary-mismatch-python-fallback` |
| `test_canary_exact_match_allows_agentmesh_authority` | `canary-exact-match-agentmesh-authority` |
| `test_python_authority_ignores_agentmesh_sibling_set` | `python-authority-ignores-agentmesh-set` |
| `test_dual_apply_marker_blocks_all` | `dual-apply-marker-blocks-all` |

The classifier and resolver assertions of those tests are also ported to Rust in
`tests/parity.rs` (`classifier_decisions_match_the_python_tests`,
`resolver_decisions_match_the_python_tests`), so they hold even when the fixture
directory changes.

## Out of scope for this slice

These cases in the same Python file belong to the `agentmesh_ledger.py` slice,
the apply script or the event-kind registry, not to a pure precedence port:

| Python test | Why it is out of scope |
| --- | --- |
| `test_apply_script_dry_run_uses_python_only` | Spawns `apply-backlog-promotions.py` in a temporary vault; it proves the dry-run path, not the precedence decision. |
| `test_event_kinds_cover_plan_codes` | Asserts `AGENTMESH_EVENT_KINDS` in `agentmesh_ledger.py`, the ledger slice's registry. |
| `test_append_secret_free_event_to_tmp_ledger` | Builds and appends a ledger event through `agentmesh_ledger.py`; this crate never writes an event. |

## Synthetic cases the Python tests imply but do not cover

- `unknown-authority-mode-coerced-to-python`: an authority mode outside the four
  known values loads as `python`.
- `shadow-error-artifact-needle` / `shadow-error-not-artifact-needle`: an error
  whose text names a release artefact (`release-manifest sha256 mismatch for
  toolchain pin`) versus one that does not.
- `compare-empty-object` / `compare-absent`: an empty compare is present but not
  ok, an absent one was never taken (`compare_missing`).
- `agentmesh-apply-authority-under-python-mode`: `apply_authority: "agentmesh"`
  while `authority_mode` is `python`; the resolver does not honour it.
- `python-selector-failure-forbids-apply`,
  `python-compact-absent-forbids-apply`: both reach the `none`/`forbid_apply`
  branch, the second from a mode where a shadow match exists.
- `shadow-skipped-when-absent`, `agentmesh-mode-shadow-skipped`: the
  `agentmesh_shadow_skipped` branch, including the canary/agentmesh case where
  nothing failed and nothing shadowed, so the mode's own authority stands.
- `detail-code-truncated-at-80`, `shadow-error-empty-detail`: the 80-character
  limit and the `shadow_failed` fallback.
- `canary-artifact-invalid-fallback`: an artefact failure under canary keeps the
  `agentmesh_fallback_taken` event kind.
- `agentmesh-mode-exact-match`, `apply-both-forbidden-always-true`,
  `identity-mismatch-before-missing-compare`: the AgentMesh apply branch, the
  never-apply-both invariant as its own case, and branch order (identity is
  checked before a missing compare).
- `resolve-forbid-apply`, `resolve-apply-both-flag-without-dual`: both
  nothing-is-applied branches and the cleared age boost.
- `resolve-agentmesh-authority-blocked`,
  `resolve-agentmesh-authority-without-agentmesh-candidates`,
  `resolve-agentmesh-authority-selected`: the AgentMesh branch with a blocking
  failure code, with an empty AgentMesh list, and with a selected set.
- `resolve-python-authority-without-agentmesh-set`,
  `resolve-shadow-mode-ignores-agentmesh-set`, `resolve-missing-run-context`:
  the Python branch without a sibling set, under shadow mode, and with no
  `run_context` at all.
- `resolve-filters-non-object-rows`, `resolve-empty-candidate-lists`: non-object
  rows filtered out of all three lists, and empty lists.
