# OKF artifact contract parity fixtures

The expected files are generated from the vault's `okf_artifact_contract.py`.
Each `<name>.input.json` is a stdio request with an `op` field (`sha256_bytes`,
`normalize_path`, `canonical_graph_payload`, `normalized_graph_hash` or
`validate_graph`); the generator calls the matching Python function directly
and writes `<name>.expected.json`. For `validate_graph` it writes the request's
`source_files` into a temporary synthetic root and calls the real
`validate_graph` against it. A raised `ArtifactContractError` becomes the kit's
`failed` document with the message `"<code>: <message>"`. The generator never
runs a Multica command, never runs the vault's `mise` pin, never reads the real
vault and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/okf-artifact-contract/testdata/generate_expected.py
```

The generator imports `okf_artifact_contract.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The input files are hand-authored and committed (the graph hashes and source
hashes inside them were computed with the Python module); only the expected
files are regenerated. Inputs are synthetic: no real vault path, project id or
Multica id appears in them.

`validate-windows-*` fixtures pin how pathlib on Windows classifies a
leading-slash or drive-letter path and a backslash separator, which differs on
POSIX. The generator regenerates them only on Windows and skips them elsewhere.

## Coverage

- `sha256-*`: empty, ASCII, multiline and non-ASCII text.
- `normalize-path-*`: backslashes, leading, repeated and trailing slashes, `.`
  and `..` segments, the empty string, `.` and `/`.
- `canonical-*`: both fields dropped, unrelated keys kept, nodes and edges
  sorted, tie stability, missing and non-string sort keys, non-ASCII order, no
  `nodes`/`edges` keys.
- `hash-*`: `generated_at` and the hash field ignored, input order ignored, a
  node field and non-ASCII content change the hash, escapes and nested key order.
- `validate-*`: every check in Python's order. Schema (v1 refused by default,
  accepted with `require_v2: false`, unknown, missing, non-string); array
  fields; each count; warnings; the hash; each missing, blank or non-string node
  field; duplicate ids; v2 `namespace`/`sensitivity` and the same node under v1;
  `index.md` skipped; a stale source; relative `path_escape`; a source absent
  from `source_files`; valid nested and `..`-inside-root sources; each missing
  edge field; unknown `from_id`/`to_id`; candidate Decisions through
  `record_status`, `decision_status` and `status`, the `" Adopted "` case, the
  first-truthy-status rule; each rejected `origin`/`review_status`; and the
  ordering fixtures (`validate-order-*`, `validate-warnings-before-hash`, ...).

## Python behaviours the fixtures pin

- A source absent from `source_files` is `invalid_file` /
  `path is not a regular file: <path>`, not `missing_path`: Python's
  `validate_graph` calls `secure_path(..., regular_file=True)` and never
  `must_exist=True`.
- `validate_graph` hashes the graph before it looks at any node, so a node that
  is not an object makes Python raise `AttributeError` rather than a contract
  error. Those requests are `invalid_request` in the port, covered by
  `tests/parity.rs` rather than by a fixture, because Python gives no document
  to compare.

## Float and integer boundary

Hashed graphs should hold strings, booleans, `null` and integers. The port
serializes numbers with `serde_json`, which matches Python for integers and
ordinary floats (`1.5`) but not for exponent notation (`1e21` against Python's
`1e+21`), and it reads integers above `u64::MAX` as floats. Fixtures avoid
both; `README.md` repeats the boundary.
