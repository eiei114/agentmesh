# Secret-free AgentMesh shadow ledger events

This crate ports `agentmesh_ledger.py`: the secret-free ledger event a dual run
appends for the weekly summary and the dogfood exit verifier. It builds the
event and runs the redaction guard, and it stops there — no clock, no ledger
write, no selector, no Multica call.

Ported:

- `AGENTMESH_EVENT_KINDS` as the exact ten-member set, with the same fallback
  kind (`agentmesh_shadow_skipped`) for anything outside it;
- `build_agentmesh_shadow_event` — the `controller`/`run_source`/`project_key`
  defaults, the unknown-`event_kind` coercion, `result_type` from whether a
  `failure_code` exists, the fixed `feedback_note` template, the `bool()`
  coercions, the `list()` projections of both candidate-key lists,
  `apply_both_forbidden: true`, and the optional `shadow_*` block whose
  `shadow_error_class` is written only when the shadow reported an error *and*
  a failure code exists;
- the redaction guard from `append_agentmesh_shadow_event` — refuse an
  `event_kind` outside the registry, refuse any key whose lowercase name
  contains `token`, `authorization`, `password`, `api_key`, `raw_snapshot` or
  `sidecar_body`, and hand back the event a caller would append.

Two things deliberately stay in the vault: `now_jst()` (the request carries the
timestamp) and `append_feedback_event` (the crate never writes). The weekly
summary, the dogfood verifier and the ledger file itself are out of scope.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request names its operation in `op`:

| `op` | Additional request fields | Result |
| --- | --- | --- |
| `build_agentmesh_shadow_event` | `now_jst`, `precedence`, `cfg_tag`, `cfg_commit`, `cfg_target`, `release_manifest_sha256`, `shadow`, `controller`, `run_source`, `project_key` | the ledger event |
| `validate_ledger_event` | `event` (object) | the same event when the guard accepts it |
| `event_kinds` | — | `{"event_kinds": [...]}`, sorted |

Field names match the Python keyword arguments, so a shadow comparison is a
plain JSON comparison. `precedence` is the document `classify_shadow_outcome`
returns; `shadow` is the shadow run result, where an absent or `null` value
means the dual run was not requested and `{}` means it ran and reported
nothing. `controller`, `run_source` and `project_key` default to
`backlog-promoter`, `autopilot` and `vault`.

A request that is not an object, a missing or unknown `op`, a missing
`now_jst`/`cfg_*`/`release_manifest_sha256` or `precedence`, a `shadow` that is
neither an object nor `null`, and an event the guard refuses, all return
`{"error": {"kind": "invalid_request", "message": ...}}` with exit 2.

## Timestamp

`ts` is never invented here. The caller reads the clock and passes `now_jst` as
an ISO-8601 string; the event writes it verbatim, and every parity fixture
supplies its own value and asserts the round-trip.

## Known boundaries

Deliberate divergences, none of which a real call reaches:

- A `python_candidate_keys`/`agentmesh_candidate_keys` that is a mapping projects
  its keys in this crate's sorted order where Python uses insertion order; a
  truthy scalar is an `invalid_request` rejection instead of Python's
  `TypeError`. A string splits into characters, exactly as Python's `list()`
  does.
- `py_str`/`py_repr` follow Python's spelling for scalars; a container rendered
  in the `feedback_note` uses this crate's sorted key order and Rust's float
  spelling. No real precedence document puts a container in `authority_mode`,
  `apply_authority` or `failure_code`.
- The guard reports the first forbidden key it finds; with more than one, Python
  would report whichever was inserted first and this crate reports the
  alphabetically first. One refusal per event is the contract.
- The event's keys are emitted in sorted order; `check_parity` compares JSON
  values, so key order is not part of the contract.

See [fixture regeneration](testdata/README.md) for the Python command behind
every expected file.
