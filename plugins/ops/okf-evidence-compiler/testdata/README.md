# OKF evidence compiler parity fixtures

The expected files are generated from the vault's `okf_evidence_compiler.py`.
Each `<name>.input.json` is a stdio request with an `op` field (see the crate
README); `generate_expected.py` calls the matching Python function and writes
`<name>.expected.json`. An `EvidenceCompilerError` is written as the Python CLI
body `{"ok": false, "error": {"code", "problem", "cause", "fix"}}`. The scripts
write notes, contracts and graphs only to a throwaway temporary directory; they
never run a Multica command, qmd or the vault's `mise` pin, and they write only
files in this directory.

`generate_expected.py` replaces the Python module's clock and directory reads
with the request's own data: `generated_at` and `duration_ms` are the inputs,
`deadline_after_sources` makes the hard deadline pass after that many sources
were examined, and `discover_qmd` returns the request's `discovery` when it has
an `error` key (an absent `error` key is `discovery_override`).

From the repository root:

```sh
python plugins/ops/okf-evidence-compiler/testdata/generate_inputs.py
python plugins/ops/okf-evidence-compiler/testdata/generate_expected.py
```

Both scripts import the vault modules from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read them from elsewhere.
`generate_inputs.py` is the single definition of every case. It rewrites all
`*.input.json` files with synthetic data (no real vault path, issue ID or
secret) and takes the `source_hash` and `normalized_graph_hash` values of the
graph cases from the vault's `okf_artifact_contract.py`; run it only when a case
changes. `generate_expected.py` rewrites every `*.expected.json`.

A value `{"$repeat": [unit, times]}` anywhere in an input stands for
`unit * times`; it keeps the oversize and truncation cases small on disk.
`generate_expected.py` and `tests/parity.rs` both expand it before use.

## Reused vault cases

| Vault test | Fixture |
| --- | --- |
| `decision_packet_uses_two_hop_graph_and_citations` | `vault-decision-packet-uses-two-hop-graph-and-citations` |
| `invalid_query_and_namespace_fail_before_discovery` | `vault-invalid-query-fails-before-discovery`, `vault-invalid-namespace-fails-before-discovery` |
| `restricted_path_is_excluded` | `vault-restricted-path-is-excluded` |
| `stale_or_v1_graph_falls_back_without_serving_it` | `vault-stale-or-v1-graph-falls-back-without-serving-it` |
| `candidate_decision_is_filtered_from_current_scope` | `vault-candidate-decision-is-filtered-from-current-scope` (plus `vault-candidate-decision-served-in-review-scope`) |
| `candidate_does_not_consume_current_source_budget` | `vault-candidate-does-not-consume-current-source-budget` |

`test_sqlite_cache_matches_graph_counts` stays out of this slice.

## Fixture groups

Name prefixes group the branches: `contract-*` (fence missing or unclosed, v1
schema, fixture count/order/duplicates, missing namespace or source, inline,
block and quoted list forms, regular-expression backtracking oddities, CRLF,
BOM), `request-*` (every `validate_request` branch and bound with its exact
message), `qmd-path-*` (aliases, `qmd://`, percent escapes, backslashes, line
numbers, an unknown prefix), `path-*` (every `path_allowed` outcome, mixed case),
`serves-*` (every `node_serves_default` branch, v1 and blank statuses),
`expand-*` (one and two hops, ignored edges, unknown endpoints, fanout, node cap,
cycle, seeds not in the graph, ordering), `scan-*` (scoring, tie order, oversize
notes, rejected paths, roots), `split-*` (CRLF, unterminated frontmatter, nested
and repeated headings), `extract-*` (both kinds, alias headings, `Status`
fallback, reference joining, the 8192 cut, every Decision Record error),
`scope-*` (every status in every scope) and `packet-*` (supported, conflicting
and unresolved claims, `complete`/`partial`/`no_evidence`, `non_serving_decision`
and `hard_timeout`, graph failures, provenance, source priority and the 64 KiB
truncation loop including the exact boundary).
