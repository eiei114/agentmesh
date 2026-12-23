# OKF PoC graph importer parity fixtures

The expected files are generated from the vault's `okf_poc_graph_importer.py`.
Each `<name>.input.json` is a stdio request with an `op` field; the generator
calls the matching Python function directly and writes `<name>.expected.json`.
Ops that need files write the request's `bundle_files` (under `bundle/`, or
under the request's `bundle_path` for `graph_payload`) and `source_files` into
a temporary synthetic root as raw UTF-8 bytes and call the real function
against it. A raised `ImportError` becomes the kit's `failed` document with the
same message; the only message that names a path, `OKF bundle index.md not
found`, is rewritten to the bundle label `index.md`. The generator never runs a
Multica command, never runs the vault's `mise` pin, never reads the real vault
and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/okf-poc-graph-importer/testdata/generate_expected.py
```

The generator imports `okf_poc_graph_importer.py` (and the exporter, artifact
and decision contract modules it imports) from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: no real vault path, project id or Multica
id appears in them. Bundle and source paths are lowercase POSIX paths, so
Python's `Path` ordering and existence checks give the same answer on Windows
(where they ignore case) and elsewhere.

## Coverage

- Value helpers: `sha256-*`, `yaml-unquote-*` (every quote and escape form),
  `normalize-bundle-rel-*`, `normalize-generated-at-*`, `payload-hash-*`,
  `bundle-hash-*` (component order, NUL separators, raw CRLF bytes).
- Frontmatter: `split-frontmatter-*` (missing, unterminated, CRLF, CR, closing
  line with spaces), `parse-frontmatter-*` (scalars, `[]`, nested map,
  list-of-maps, bare `- value`, blank lines, lines without a colon, tab
  indentation, empty keys).
- Links: `resolve-link-*` (percent escapes, fragments, queries, external
  schemes, empty and whitespace hrefs, parent traversal inside and outside the
  root, absolute paths), `index-paths-*` (missing index, no links, missing
  target warnings, duplicates, anchors, CRLF), `index-edges-*`.
- Nodes: `node-from-concept-*` (each missing required field and the list
  repr, Decision metadata and every Decision error, null and empty
  `content_hash`/`status`), `verify-sources-*`, `serves-default-*` (every
  Decision status source), `metadata-values-*` (every value shape),
  `resolve-target-*` (wiki wrappers, aliases, anchors, source match, unique and
  ambiguous bare filenames).
- Edges: `relation-*` (every phrase and the precedence between them),
  `edge-id-*`, `make-edge-*` (every relation and the unknown fallback),
  `frontmatter-edges-*` and `markdown-edges-*` (links, supersedes, headings,
  images, anchors, missing targets, non-serving Decisions), `dedupe-*`,
  `safety-*` (every `validate_edge_safety` error and its order).
- `graph-*`: `graph_payload` for v1 and v2, `serving_valid` true and false,
  node, edge and warning ordering, the unsupported selector and the missing v2
  arguments (including the order in which they are reported), source path
  forms, CRLF and Unicode bundles and every importer error.

## Python behaviours the fixtures pin

- v1 hashes the payload with every `generated_at` key normalized. v2 calls the
  artifact contract, which drops only the top-level `generated_at`, so the
  edge `generated_at` values change a v2 hash.
- `graph_payload` reports a missing or unsupported v2 argument only after the
  whole bundle was read, so an earlier index or concept error wins.
- A candidate Decision (or any `Decision` that is not `adopted`) produces no
  frontmatter or Markdown edges, but it can still be the target of one.
- `bundle_hash` orders by path components, not by the joined string.
