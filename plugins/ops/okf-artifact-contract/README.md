# OKF artifact contract

This crate ports the pure safety rules of `okf_artifact_contract.py`, the shared
contract for local OKF derived artifacts. Python remains authoritative until a
separate owner decision switches a controller; shadow wiring stays in the vault.

Ported: `sha256_bytes`, `normalize_path`, `canonical_graph_payload`,
`normalized_graph_hash` and the rules of `validate_graph` (schema, array and
count checks, source warnings, hash, node and edge fields, v2 namespace and
sensitivity, source hash and path checks, candidate Decision Records and
non-explicit edges), with Python's order of checks and message text.

Not ported: `secure_path` on disk, `load_graph` and `atomic_write_json`. The crate
reads no file, checks no path on disk, creates no directory or temp file and
uses no clock, process, network or Multica call. The vault wrapper reads the
graph and the source files and writes the returned bytes.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `sha256_bytes` | `text` (UTF-8 string) | `{"sha256": "sha256:<hex>"}` |
| `normalize_path` | `path` (string) | `{"path": "<normalized>"}` |
| `canonical_graph_payload` | `graph` (object) | the canonical object |
| `normalized_graph_hash` | `graph` (object) | `{"hash": "sha256:<hex>"}` |
| `validate_graph` | `graph` (object), optional `require_v2` (boolean, default `true`), optional `source_files` (object: normalized repo-relative path to UTF-8 text) | the graph, unchanged |

A contract failure is the kit's `failed` document with the message
`"<code>: <message>"`, for example
`{"error": {"kind": "failed", "message": "stale_graph: source hash differs: docs/a.md"}}`.
Codes: `unsupported_schema`, `invalid_graph`, `stale_graph`,
`graph_hash_mismatch`, `path_escape`, `invalid_file` and `unsafe_graph`.
A request that is not an object, has an unknown `op` or a missing or wrong-typed
field is `invalid_request`.

## Boundaries

- Source paths are checked lexically against `source_files`. A source absent
  from the map reports Python's `invalid_file` (`path is not a regular file`),
  because Python calls `secure_path` with `regular_file=True`. Symlink and
  absolute-path resolution against the real root stay with the wrapper.
- Numbers: hash graphs that use strings, booleans, `null` and integers.
  Exponent floats (`1e21` against Python's `1e+21`) and integers above
  `u64::MAX` do not serialize like Python.
- Where Python would raise a non-contract exception (a node or edge that is not
  an object, an array or object as `schema_version`, an edge endpoint or a sort
  key) the request is `invalid_request`.

Parity fixtures and the command that generates them are in
[`testdata/README.md`](testdata/README.md).
