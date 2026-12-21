# OKF evidence compiler

This crate ports the deterministic core of `okf_evidence_compiler.py`: it turns
one evidence query into an `evidence-packet.v1` document. It validates the
reviewed v2 contract and the request, expands a discovered seed set over the
derived graph, extracts Decision/AgentRun fields from notes, decides which
decisions may serve a scope, and assembles claims, relations, trace and health.
Python remains authoritative until a separate owner decision switches a caller.

Ported: the constants (`SCRIPT_VERSION`, `PACKET_SCHEMA`, `KINDS`,
`SENSITIVITY`, `MAX_QUERY_BYTES`, `MAX_SOURCE_BYTES`, `MAX_PACKET_BYTES`),
`EvidenceCompilerError`, `Contract`, `Request`, `_yaml_list`, `load_contract`,
`validate_request`, `qmd_path`, `path_allowed`, `node_serves_default`,
`graph_expand`, `manifest_scan`, `split_note`, `extract_fields`,
`decision_scope_allows`, `_evidence` and `compile_packet`.

Not ported, and not exposed: discovery (`run_qmd`, `_kill_process_tree`,
`discover_qmd`), the SQLite cache (`build_sqlite_cache`), the evaluation harness
(`evaluate`), the argparse CLI and the Windows subprocess policy. The vault
wrapper supplies discovery results and note text.

The crate is pure: no filesystem, clock, process, network or Multica call. It
depends on the shipped `okf-artifact-contract` (graph validation, path
normalisation) and `okf-decision-contract` (Decision metadata normalisation).

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. Operations
that need the contract take `contract_text` (the contract file's text, parsed by
`load_contract`) or `contract` (the object `load_contract` returns). `request`
is Python's `Request`: `kind`, `query` and `namespace` are required;
`sensitivity_ceiling` (`internal`), `max_sources` (6), `timeout_ms` (30000),
`mode` (`hybrid`) and `decision_scope` (`current`) default as in Python.

| Operation | Additional fields | Result |
| --- | --- | --- |
| `load_contract` | `text` | `{namespaces, default_sensitivity, restricted_fragments, evaluation_source, fixture_ids, agent_run_ids}` |
| `validate_request` | contract, `request` | `{"ok": true}` |
| `qmd_path` | `value` | `{"path": ...}` |
| `path_allowed` | contract, `request`, `path` | `{"allowed": bool, "reason": ...}` |
| `node_serves_default` | `node` | `true` / `false` |
| `graph_expand` | `graph`, `seeds`, optional `max_hops` (2), `max_nodes` (100), `fanout` (20) | `{"paths", "edges", "limited"}` |
| `manifest_scan` | contract, `request`, `notes`, optional `limit` (12) | `{"paths": [...]}` |
| `split_note` | `text` | `{"front": {...}, "headings": [[title, content], ...]}` |
| `extract_fields` | `kind`, `text` | the fields object |
| `decision_scope_allows` | `fields`, `scope` | `true` / `false` |
| `compile_packet` | contract, `request`, `notes`, `graph`, `discovery`, `generated_at`, `duration_ms`, optional `deadline_after_sources` | the packet |

`notes` is a list of `{"path", "text"}` pairs: everything Python would read from
the vault. `compile_packet` also uses them as the source files of the graph
check. `graph` is the graph JSON or `null`.

`discovery` stands for the discovery step:

- `{"seeds": [...]}` is Python's `discovery_override` (no `discover` trace
  stage).
- `{"seeds": [...], "error": null | "<code>[:detail]", "reason_codes": [...]}`
  is the outcome of `discover_qmd`: a `discover` stage is traced, and an error
  switches to `manifest_scan` over the notes (`mode_used` `manifest_scan`,
  `fallback_reason` the code before the first `:`).
- It may be absent only in `graph_only` mode, which seeds nothing.

`generated_at` and `duration_ms` are the two non-deterministic packet fields, so
fixtures compare byte for byte. `deadline_after_sources` replaces Python's
`time.monotonic()` deadline: it is the number of sources examined before the
hard deadline passes (`0` = already passed). Trace stage `duration_ms` values
are not measured and are always `0`.

## Errors

An `EvidenceCompilerError` is returned as the Python CLI body
`{"ok": false, "error": {"code", "problem", "cause", "fix"}}` (`cause` is the
code, as the CLI prints it) with Python's exact messages: `invalid_contract`,
`invalid_kind`, `invalid_query`, `invalid_namespace`, `invalid_sensitivity`,
`invalid_limit`, `invalid_mode`, `invalid_decision_scope` and
`invalid_decision_record`. An unknown `op`, or a missing or mistyped field,
returns `{"error": {"kind": "invalid_request", ...}}` (exit 2).

## Rules worth pinning

- Contract parsing reproduces Python's regular expressions, including
  backtracking: an inline `[a, b]` list wins over a block list, items lose
  surrounding quotes, blank items are dropped from inline lists only, and a
  block list keeps whatever lines the regular expression swallows. The fixture
  IDs must be exactly `Q01..Q20`, in order.
- `path_allowed` tests `/data/okf-` and `/data/okf_` and the restricted
  fragments on the lowercased normalised path, but the namespace roots on the
  path as given.
- `graph_expand` only follows `explicit` + `accepted` edges between nodes that
  serve the default scope, breadth first with 2 hops, 100 nodes and a fanout of
  20, links ordered by `(relation_type, edge_id, neighbour_id)`.
- `compile_packet` orders accepted paths by source-priority tier, then by their
  first index, and truncates to `max_sources` after skipping Decision evidence
  outside the scope (`non_serving_decision`). Claims are `supported`,
  `conflicting` or `unresolved`; the packet is `no_evidence`, `complete` or
  `partial`. While the packet serialises (Python's `json.dumps` separators)
  above 64 KiB, every excerpt is halved and `fallback_reason` becomes
  `excerpt_truncated` when it was empty.

## Boundaries that differ from Python

- Python's `status = "fallback"` branch in `compile_packet` is dead code (it
  only runs when evidence exists and then keeps the status), so `fallback` is
  never a packet status; the reason is in `fallback_reason`. The port keeps this.
- A note that is not among `notes` behaves like a file Python cannot read: the
  packet skips it, and a graph node whose source is missing reports
  `invalid_file`. Path checks are lexical, as in `okf-artifact-contract`.
- Python would raise `IndexError` for a `qmd://` value with fewer than four
  `/`-separated segments, and a non-`EvidenceCompilerError` for graph fields it
  cannot `str()`; those are `invalid_request` here.
- `\d` in `qmd_path` is ASCII digits only.
- `Contract.agent_run_ids` is a Python set; it is returned sorted.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
