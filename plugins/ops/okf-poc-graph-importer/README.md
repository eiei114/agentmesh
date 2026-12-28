# OKF PoC graph importer

This crate ports the deterministic core of `okf_poc_graph_importer.py`: it
consumes an already-exported OKF bundle and builds the explicit derived graph.
Python remains authoritative until a separate owner decision switches a
controller; shadow wiring stays in the vault.

Ported: `yaml_unquote`, `split_frontmatter`, `parse_frontmatter_block` (the
exporter's YAML subset), `resolve_bundle_link` / `normalize_bundle_rel`,
`extract_index_concept_paths`, `node_from_concept` (with the shipped Decision
Record normalization), `verify_source_hashes`, `relation_from_context`,
`node_serves_default`, `metadata_values`, `resolve_metadata_target`,
`edge_id_for`, `make_edge`, the index, frontmatter and Markdown edge
extractors, `dedupe_edges`, `validate_edge_safety`, `bundle_hash`,
`normalize_generated_at_for_hash`, `normalized_payload_hash` and
`graph_payload` for the v1 and v2 payloads. Behaviour, order of checks and
message text follow the module.

Not ported: QMD discovery and retrieval, evaluation, report rendering, JSON
file writes, `parse_generated_at`, the filesystem path helpers and the CLI. The
crate reads no file, clock, process, network or Multica state.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. The vault
wrapper reads the bundle and source notes and passes them in:

- `bundle_files`: object of bundle-relative POSIX path to UTF-8 text, for
  example `{"index.md": "...", "types/issue/a.md": "..."}`. Keep paths
  normalized and use the same letter case the wrapper wrote.
- `source_files`: object of vault-relative path to UTF-8 text. A note is found
  by the lexical form of the concept's `source_path` (`.` and empty segments
  drop out, `..` pops); an absolute or root-escaping path is never found.
- `bundle_path`: the label written to the payload (Python derives it from the
  directory, here it is supplied).
- `generated_at`: the timestamp (Python reads the clock; here it is supplied).
- `graph_schema` (`"v1"` by default or `"v2"`), `namespace`, `sensitivity`:
  v2 requires both strings to be non-empty.

| Operation | Request fields | Result |
| --- | --- | --- |
| `graph_payload` | `bundle_files`, `source_files`, `generated_at`, `bundle_path`, optional `graph_schema`, `namespace`, `sensitivity` | the graph payload |
| `sha256_bytes` | `text` | `"sha256:<hex>"` |
| `yaml_unquote` | `value` | string |
| `split_frontmatter` | `text`, `rel_path` | `[frontmatter, body]` |
| `parse_frontmatter_block` | `frontmatter` | object |
| `resolve_bundle_link` | `from_rel`, `href` | bundle-relative path or `null` |
| `normalize_bundle_rel` | `rel` | string |
| `extract_index_concept_paths` | `bundle_files` | `[paths, warnings]` |
| `node_from_concept` | `bundle_files`, `bundle_rel` | node |
| `verify_source_hashes` | `source_files`, `nodes` | warnings |
| `relation_from_context` | `context`, optional `fallback` | relation type |
| `node_serves_default` | `node` (`type`, `record_status`, `status`) | boolean |
| `metadata_values` | `value` | list of strings |
| `resolve_metadata_target` | `raw_target`, `nodes` | node or `null` |
| `edge_id_for` | `from_id`, `to_id`, `relation_type`, `source_path`, `evidence_anchor` | `"edge--<24 hex>"` |
| `make_edge` | the `edge_id_for` fields plus `source_hash`, `generated_at` | edge |
| `extract_frontmatter_link_edges` | `node`, `nodes`, `bundle_files`, `generated_at` | `[edges, warnings]` |
| `extract_markdown_link_edges` | `node`, `nodes`, `bundle_files`, `generated_at` | `[edges, warnings]` |
| `extract_index_edges` | `nodes`, `bundle_files`, `generated_at` | `[index_node, edges, warnings]` |
| `dedupe_edges` | `edges` | edges, last per id, sorted by id |
| `validate_edge_safety` | `edges` | `null` |
| `bundle_hash` | `bundle_files` | `"sha256:<hex>"` |
| `normalize_generated_at_for_hash` | `value` | the value with every `generated_at` replaced |
| `normalized_payload_hash` | `payload` | `"sha256:<hex>"` |

Results are the JSON the Python function returns (dataclasses as objects,
tuples as arrays). A Python `ImportError` is the kit's `failed` document with
the same message; the one message that names a path reports the bundle label:
`OKF bundle index.md not found: index.md`. A request that is not an object,
has an unknown `op` or a missing or wrong-typed field is `invalid_request`.

The missing-field message prints Python's list repr, for example
`concept file missing required frontmatter fields ['title', 'source_hash']: types/issue/a.md`.

## Boundaries

- Paths are POSIX and lexical. A link's escape from the bundle root is judged
  without following symlinks, a backslash is an ordinary character and an
  absolute `href` never resolves.
- `bundle_hash` orders files by path components, as Python's `Path` ordering
  does, so `a/b.md` sorts before `a.md`.
- Concept and index text is read with Python's universal newlines; the index
  node's `source_hash` and the bundle hash use the raw bytes.
- A YAML-subset value that is not text is stringified like Python `str()` for
  text, integers, booleans, `null`, lists and maps. Floats outside the plain
  decimal range are `invalid_request`.
- Where Python would raise a non-contract exception (a concept file the index
  names but `bundle_files` lacks, a malformed node or edge object) the request
  is `invalid_request`.
- Hashed payloads should hold strings, booleans, `null`, integers and the `1.0`
  edge confidence; exponent floats do not serialize like Python's `repr`.
- v2 goes through `agentmesh-ops-okf-artifact-contract`, which drops only the
  top-level `generated_at` before hashing: the `generated_at` on each edge
  still changes a v2 hash. v1 normalizes every `generated_at` key.

Parity fixtures and the command that generates them are in
[`testdata/README.md`](testdata/README.md).
