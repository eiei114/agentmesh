# Python parity fixtures

Every request is synthetic: no real catalog, benchmark, agent, issue or
provider model data, no paths and no secrets. Each expected file is produced by
the Python implementation, never written by hand. From the repository root
(Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/rank-free-models/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/rank-free-models.py"
cargo test -p agentmesh-ops-rank-free-models --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/rank-free-models/testdata/generate_expected.py "$env:VAULT_SCRIPTS/rank-free-models.py"
cargo test -p agentmesh-ops-rank-free-models --test parity
```

The generator imports `rank-free-models.py` by path and calls the real
`score`, `evaluate`, `task_models` and `render_summary`. For `evaluate` the
request carries the `zero_cost` flag the controller computes with
`free_model_slot.zero_cost(meta)`, so the generator imports that one function
from the same source directory; the crate itself never imports the module. The
summary cases build their rows the way `main()` does — `evaluate`, then
`match_model`-shaped benchmark, then real runs, then `score` — so the fixtures
exercise the ported functions on their real inputs.

`cargo test` needs no Python and no vault checkout: `check_parity` compares
every pair, one test asserts every operation is reachable from a fixture, and
one compares the local `passing` with the sibling
`agentmesh-ops-free-model-slot` port over every gate combination.

## Case map

- `score`: `score-no-real-runs` (neutral `.5`), `score-every-run-completed`,
  `score-mixed-non-infra-failures`, `score-infra-runs-ignored`,
  `score-zero-counts-are-neutral`, `score-missing-quality-uses-prior`,
  `score-missing-benchmark-uses-prior`, `score-caps-context-and-output`,
  `score-negative-limits-are-zero`, `score-partial-limit`,
  `score-third-rounds` (a value that only differs in the third decimal).
  These adapt `test_benchmark_dominates_and_no_data_neutral` from
  `test-free-model-slot.py` and `test_percentiles_ties_singletons_and_weights`
  from `test-free-model-benchmarks.py`.
- `evaluate`: `evaluate-passing`, `evaluate-paid`, `evaluate-unavailable`,
  `evaluate-deprecated`, `evaluate-retired`, `evaluate-no-tool-call`,
  `evaluate-tool-call-not-boolean` (`"true"` is not `True`),
  `evaluate-exhausted`. These adapt
  `test_every_gate_and_both_evals_required`,
  `test_catalog_rejections_never_invoke_model` and
  `test_catalog_availability_without_model_calls`.
- `task_models`: `task-models-usage-provider`,
  `task-models-usage-without-provider`, `task-models-empty`,
  `task-models-fields`, `task-models-empty-and-false-usage`.
- `render_summary`: `render-summary-matched-missing-vendor` (a matched
  independent metric, a missing metric, a vendor-reported metric and an
  unavailable model that must not render), `render-summary-gate-reasons` (a
  model failing three gates in `evaluate` order — `not_deprecated`,
  `tool_metadata`, `not_exhausted`, which sorted order would have swapped —
  plus a signal read error), `render-summary-all-sources-unavailable` (every
  source reports its error), `render-summary-no-lane-plan`,
  `render-summary-empty-lane-plan` (`- No lane changes.`),
  `render-summary-populated-lane-plan` (reassign, add with `ID after copy`, an
  update with a real id and rank, two deferred rows, a raised global cap) and
  `render-summary-deferred-lane-plan` (deferred rows with no action).
