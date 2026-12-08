# Python parity fixtures

Each input is one tick summary request: the `exit` code and captured
`stdout`/`stderr` of every stage the tick runs, plus `drain_active`. The expected
document is exactly what the vault's `run_tick` returns for it. The generator
calls the real controller with a fake step that returns the request's collected
results, so no subprocess runs, the selector is never invoked, supply is never
topped up, nothing is promoted and no state is written.

From the repository root, with `VAULT_ROOT` pointing at the notes checkout:

```sh
python plugins/ops/run-backlog-promoter-tick/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-run-backlog-promoter-tick --test parity
```

The generator imports `run-backlog-promoter-tick.py` and the sibling modules it
imports from that `Scripts/` directory. Nothing else is read from the vault:
every step result, the drain state and the selector document are already in the
request. `cargo test` needs no Python and no vault checkout.

## Request shapes

| field | meaning |
| --- | --- |
| `drain_active` | the caller's read of the review drain marker |
| `steps.<stage>.exit` | the step's exit code |
| `steps.<stage>.stdout` | the step's captured stdout, `null`/absent for empty |
| `steps.<stage>.stderr` | the step's captured stderr, `null`/absent for empty |

A stage key is one of `metadata_compact`, `contract_normalize`,
`review_reconcile`, `review_coverage`, `sdk_codemod`, `supply_topup`,
`selector` and `apply`; the crate's `STAGES` maps each to the script Python
runs. A stage the tick does not reach is left out of the fixture, which is how a
tick in drain mode omits `supply_topup` and how a tick that stops at the
selector omits `apply`.

## Case map

- Counts: `counts-mixed-shapes` (lists and objects counted, a string, a `true`
  and a number passed through, an absent key reported as `null`),
  `counts-missing-keys`, `counts-passthrough-values` (a negative number, a
  float and `false` kept verbatim), `counts-padded-whitespace`,
  `counts-last-json-line` (a log line before the object),
  `counts-trailing-garbage-line` (the object before a last line that is not
  JSON), `counts-unicode-line-separators` (a `U+2028` boundary).
- Unparsed step output: `counts-scalar-output` (`42`),
  `counts-array-output`, `counts-text-output`, `counts-json-null`.
- Fast exit: `fast-exit-required` (a candidate list is ignored),
  `fast-exit-stop` (`decision: "stop"`).
- No candidate: `no-candidate`, `no-candidate-drain` (labelled
  `review_drain_mode`), `no-candidate-empty-string`,
  `drain-ignores-supply-topup` (the supply stage is present but never reported).
- Apply: `promoted`, `promoted-drain`, `promoted-failed-rollup` (the tick is
  still `promoted` but `ok` is `false`), `promotion-candidates-object` (an
  object counts as its key count), `apply-age-boost-absent`,
  `apply-unparsed`, `apply-exit-nonzero`.
- Selector document: `selector-marker-only` (nothing before
  `RUN_ONLY_RESULT_JSON:`), `selector-marker-after-document`,
  `selector-unparsed-exit-zero`, `selector-exit-nonzero`.
- Bounded detail: `selector-detail-truncated` (a 400-character tail of
  multi-byte text), `selector-detail-empty`, `selector-detail-prefers-stderr`.
- Selector echo: `selector-cap-absent`, `selector-cap-empty`,
  `selector-skipped-summary`.

Every value above is synthetic: no real issue identifier, project id, board
path or selector output appears in a fixture. `tests/parity.rs` scans for them.
