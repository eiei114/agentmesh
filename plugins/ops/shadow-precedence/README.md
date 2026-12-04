# Dual-run precedence and apply-candidate selection

This crate ports `agentmesh_shadow_precedence.py`: the decision core of the
Python-vs-AgentMesh dual run. It decides which candidate set may be applied and
why, and it is the reason a shadow mismatch can never double-apply. Python stays
the apply authority until a separate owner decision switches the controller.

Ported:

- the seven failure-code constants and the two frozensets,
  `SHADOW_NONBLOCKING_FOR_PYTHON_APPLY` and `AGENTMESH_APPLY_BLOCKERS`, with
  their membership exactly as Python defines them;
- `classify_shadow_outcome` — authority-mode coercion, snapshot hashes,
  the ordered failure branches, `detail_code`, the per-mode apply matrix and
  the canary/agentmesh fallback event kinds;
- `resolve_apply_candidate_set` — the `forbid_apply`, `dual` and block-list
  branches, the ignored-sibling reason, age-boost suppression and
  `discarded_agentmesh_count`;
- `_hash_of`, `_candidate_keys` and `_artifact_invalid_error` as the same
  private helpers, including the needle list and its order.

Everything that is not a pure decision stays in the vault: the selector calls,
the snapshot capture, the ledger event (`agentmesh_ledger.py` is a separate
slice), the apply script and the shadow wiring. The crate runs no subprocess,
calls no Multica operation and writes no file.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request names its operation in `op`:

| `op` | Additional request fields | Result |
| --- | --- | --- |
| `classify_shadow_outcome` | `authority_mode`, `python_compact`, `python_ok`, `shadow`, `compare` | the decision document |
| `resolve_apply_candidate_set` | `payload` (object) | the one chosen candidate set |

Field names match the Python arguments and dict keys, so a shadow comparison is
a plain JSON comparison. A JSON `null` is Python's `None`, and `{}` stays
distinct from `None`: `shadow is None` and `shadow or {}` are different
branches, so an empty shadow object is a selector failure while an absent one
means the dual run was not requested.

A request that is not an object, a missing or unknown `op`, a `payload` that is
not an object, or a `compare.mismatch_count` Python's `int()` would reject
returns `{"error": {"kind": "invalid_request", "message": ...}}` with exit 2.
A handled decision always exits 0.

## Decisions

`classify_shadow_outcome` returns `authority_mode`, `failure_code`,
`event_kind`, `detail_code`, `compare_skipped`, `fallback_taken`,
`apply_authority`, `selection_source`, `allow_apply`, `forbid_apply`, both
snapshot hashes, both candidate-key lists and `apply_both_forbidden`.

| Mode | Failure | `apply_authority` | `event_kind` |
| --- | --- | --- | --- |
| any | Python failed or absent | `none`, `forbid_apply` | `agentmesh_python_selector_failed` |
| any | shadow absent | mode's default | `agentmesh_shadow_skipped` |
| python, shadow | any shadow failure | `python`, apply allowed | failure-specific |
| canary, agentmesh | none | `agentmesh` | `agentmesh_shadow_match` |
| canary, agentmesh | mismatch | `python`, fallback | `agentmesh_canary_mismatch_fallback` |
| canary, agentmesh | selector or artefact failure | `python`, fallback | `agentmesh_fallback_taken` |
| canary, agentmesh | identity mismatch or missing compare | `python`, fallback | `snapshot_identity_mismatch` / `agentmesh_selector_failed` |

`resolve_apply_candidate_set` returns exactly one set: `forbid_apply` and an
`apply_both`/`dual` marker choose nothing, `python`/`shadow` choose the Python
set and report
`ignored_agentmesh_candidates_under_python_authority` when the sibling set is
present, and only `apply_authority: agentmesh` under `canary`/`agentmesh`
without a blocking failure code may choose the AgentMesh set. The age-boost
actions are dropped when nothing is applied. Both operations always report
`apply_both_forbidden: true`; `tests/parity.rs` asserts it for every fixture and
for a dedicated case.

## Known boundaries

Deliberate divergences, none of which a real shadow request can reach:

- A truthy non-object `run_context` or `shadow` reads as a missing mapping where
  Python raises `AttributeError`; a candidate list that is not an array reads as
  no rows where a non-iterable would raise `TypeError`.
- `compare.mismatch_count` that Python's `int()` would reject (`"3.0"`, a
  container) is an `invalid_request` rejection instead of a traceback.
- `py_str`/`py_repr` follow Python's spelling for scalars, but a multi-key
  object is rendered in this crate's sorted key order (Python follows insertion
  order) and floats use Rust's spelling, so `1e20` prints where Python prints
  `1e+20`. Snapshot hashes and issue keys are strings, where the spellings
  agree.
- The decision document's keys are emitted in sorted order; `check_parity`
  compares JSON values, so key order is not part of the contract.

See [fixture regeneration](testdata/README.md) for the Python command behind
every expected file.
