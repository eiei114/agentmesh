# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash (or run the two commands on their own lines in PowerShell):

```bash
python plugins/ops/agentmesh-shadow-ledger/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/agentmesh_ledger.py"
cargo test -p agentmesh-ops-agentmesh-shadow-ledger --test parity
```

The generator imports `agentmesh_ledger.py` by path with `importlib`, so no
controller, apply script or Multica call runs, and it imports the sibling
`agentmesh_shadow_precedence.py` only to classify the one precedence document it
reuses from the Python test. It patches the ledger module's `now_jst()` to one
fixed instant before building, so no fixture invents a timestamp: the `ts` in
each expected file is the same string the request carries in `now_jst`.

Every expected file is one of:

- `build_agentmesh_shadow_event(...)`'s own return value for the matching
  keyword arguments;
- `sorted(AGENTMESH_EVENT_KINDS)` for the registry case;
- the guard's real decision: the single event line
  `append_agentmesh_shadow_event(...)` wrote into a temporary ledger directory
  when it accepts, or its `ValueError` message in the shared error document when
  it refuses. The temporary directory is deleted; nothing is written to the
  vault.

Inputs are synthetic: `AM-nnn` candidate keys, `synthetic-hash-a`/`-b` snapshot
hashes, `synthetic-cfg-commit`, `synthetic-manifest-sha256`, and a fixed
`v0.0.0-synthetic` toolchain. No real snapshot hash, issue id, agent name or
vault path appears in a fixture.

## Cases reused from `test_agentmesh_precedence_ledger.py`

| Python test | Case here |
| --- | --- |
| `test_event_kinds_cover_plan_codes` | `event-kinds-cover-plan-codes` |
| `test_append_secret_free_event_to_tmp_ledger` (builder part) | `append-secret-free-event-builder-only` |

The builder assertions of that test — `event_type`, membership of `event_kind`,
`apply_authority`, and the absence of any token-like key — are also ported to
Rust in `tests/parity.rs` (`builder_event_is_the_python_event`), and the
`feedback_note` string is pinned there as an exact string
(`feedback_note_is_pinned`), so reporting cannot drift silently.

## Out of scope for this slice

| Case | Why it is out of scope |
| --- | --- |
| `test_apply_script_dry_run_uses_python_only` | Spawns `apply-backlog-promotions.py` in a temporary vault. It proves the apply dry-run path and the precedence decision behind it, not the ledger event; it belongs to the apply script and to the `shadow-precedence` crate. |
| The `PrecedenceTests` and `NoDoubleApplyTests` classes | `classify_shadow_outcome` and `resolve_apply_candidate_set` are `agentmesh_shadow_precedence.py`, ported by the `plugins/ops/shadow-precedence` crate. |
| The appending half of `test_append_secret_free_event_to_tmp_ledger` | Writing the ledger line is `morning_news_common.append_feedback_event` in the vault; this crate returns the event and never writes. |

## Synthetic cases the Python tests imply but do not cover

- `unknown-event-kind-falls-back`: an `event_kind` outside the registry becomes
  `agentmesh_shadow_skipped` instead of failing.
- `python-candidate-keys-bare-string`: a bare string where a list of keys is
  expected. Python's `list()` splits it, so the event carries one character per
  entry; the behaviour is reproduced exactly and pinned here.
- `shadow-error-without-failure-code`: a shadow that reported an error while no
  failure code exists writes no `shadow_error_class` key.
- `bool-coercions`: `fallback_taken: 1`, `compare_skipped: "no"`,
  `allow_apply: 0` and `failure_code: ""` — Python truthiness for the three
  flags, and an empty failure code that is not `None`, so `result_type` is
  `shadow_degraded` while the note still prints `failure_code=none`.
- `defaults-applied`: no `controller`/`run_source`/`project_key` in the request,
  and no shadow result, so the whole `shadow_*` block is omitted.
- `shadow-empty-object-emits-block`: `{}` is not `None`, so the block is written
  with `shadow_backend: null`, `shadow_latency_ms: null` and `shadow_ok: false`.
- `nonempty-toolchain-and-previous-tag`: a non-empty toolchain and a precedence
  document whose keys are in reverse order and which carries the promoter
  config's `previous_tag` and `toolchain` fields. The `toolchain_*` and
  `release_manifest_sha256` fields keep their values verbatim, and the two
  fields the ledger does not own never appear in the event.
- `feedback-note-none-authority`: `None` authority and apply authority, which
  the note renders as `None`, and a null failure code rendered as `none`.
- `validate-accepts-built-event`: the built event goes through the guard
  unchanged — the event the caller would append.
- `validate-refuses-token-key`, `validate-refuses-sidecar-body-key`,
  `validate-refuses-uppercase-token-key`: the guard's two-name and
  case-insensitive refusal, with the offending key echoed in Python's spelling.
- `validate-refuses-unknown-event-kind`: an event whose `event_kind` is outside
  the registry is refused, not coerced.
