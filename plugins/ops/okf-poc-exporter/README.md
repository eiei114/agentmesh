# OKF PoC exporter

This crate ports the deterministic core of `okf_poc_exporter.py`: it turns the
reviewed OKF PoC contract markdown and allowlisted source notes into the
deterministic bundle (derived notes, `index.md`, `log.md`) and the normalized
bundle hash that ignores `generated_at`. Python remains authoritative until a
separate owner decision switches a caller. Status: unstable.

Ported: `EXPORTER_NAME`, `EXPORTER_VERSION`, `DEFAULT_CONTRACT`,
`DEFAULT_OUTPUT`, `sha256_bytes`, `normalize_newlines`, `extract_contract_yaml`
and `load_contract`, `path_matches`, `is_excluded`, `is_allowed`,
`has_balanced_scalar`, `parse_scalar`, `parse_frontmatter`, `first_h1`,
`as_string_list`, `infer_type`, `normalize_status`, `slugify`, `output_rel_for`,
the pure part of `note_from_path` (`note_from_text`), `source_is_important_issue`,
`build_link_maps`, `heading_anchor`, `escape_label`, `markdown_rel_link`,
`convert_wikilinks`, `yaml_quote`, `yaml_list`, `render_exported_note`,
`render_index`, `render_log`, `normalize_bundle_file`, `normalized_bundle_hash`
and the pure core of `export_bundle` (`plan_bundle`).

Stays in Python: `select_sources` directory discovery, `assert_safe_source`,
`note_from_path` file reads, `clean_output_dir`, `export_bundle` writes,
`normalized_bundle_hash` directory traversal, `parse_generated_at`,
`result_to_json` and the argparse CLI. The crate never opens a file, reads the
clock or calls a process; the vault wrapper supplies the contract markdown, the
source texts and the timestamp. Decision Record metadata comes from the shipped
`agentmesh-ops-okf-decision-contract` crate.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. Results are
the JSON a Python call returns (a string stays a string, a tuple is an array).
`contract` is the object `load_contract` returns (`schema_version`,
`include_globs`, `exclude_globs`, `type_vocabulary`, `status_vocabulary`);
`sources` is `[{"rel_path", "text"}]`.

| Operation | Request fields | Result |
| --- | --- | --- |
| `load_contract` | `markdown` | the contract object |
| `parse_frontmatter` | `text`, `rel_path` | `[frontmatter, body]` |
| `parse_scalar` | `value` | the scalar (string, boolean, `null` or list) |
| `infer_type` | `rel_path`, `frontmatter` | OKF type string |
| `normalize_status` | `value` (any, optional), `okf_type` | status string |
| `slugify` | `value` | slug string |
| `path_matches` | `pattern`, `rel_path` | boolean |
| `is_excluded` | `contract`, `rel_path` | first matching exclude glob or `null` |
| `is_allowed` | `contract`, `rel_path` | boolean |
| `heading_anchor` | `heading` | anchor string |
| `markdown_rel_link` | `from_output_rel`, `to_output_rel`, `heading` (optional) | relative link string |
| `yaml_quote` / `yaml_list` | `value` / `items`, `indent` (optional) | string / array of lines |
| `note_from_text` | `contract`, `rel_path`, `text` | the `SourceNote` object without `path` and `raw_bytes` |
| `convert_wikilinks` | `contract`, `sources`, `rel_path` | `[converted_body, links]` for that source |
| `plan_bundle` | `contract`, `sources`, `generated_at`, `filter_unimportant_issues` (optional) | `{source_count, files, files_written, normalized_bundle_hash}` |
| `render_exported_note` | `note` (an `ExportedNote`), `generated_at` | rendered note text |
| `render_index` / `render_log` | `exported` (array of `ExportedNote`), `generated_at`, `contract` | rendered text |
| `normalize_bundle_file` | `text` | normalized text |
| `normalized_bundle_hash` | `files` (`{rel_path: text}`) | `sha256:` hash |
| `source_is_important_issue` | `note` (`{frontmatter, status}`) | boolean |

A request that is not an object, an unknown `op`, or a missing or mistyped
field returns `{"error": {"kind": "invalid_request", ...}}`. Python's
`ExportError` (and the `ValueError` for a path without a name) returns
`{"error": {"kind": "failed", "message": ...}}` with Python's exact message.

## Where this differs from filesystem `export_bundle`

`plan_bundle` has no paths and writes nothing. It takes the sources as
`[{"rel_path", "text"}]` (the explicit `includes` mode of `export_bundle`):
sources are de-duplicated by `rel_path` (the first text wins, like
`sorted(set(rel_paths))` reading one file) and processed in sorted order, and
the first failing source reports its error. `files` holds the rendered file
text keyed by output-relative path and `files_written` lists the sorted note
outputs plus `index.md` and `log.md`; two sources that slug to the same output
path overwrite each other in `files` (as on disk) but both stay in
`files_written`. The bundle hash is computed over `files` in `rel_path` order.
`filter_unimportant_issues: true` reproduces the directory-scan mode that drops
Issue notes for which `source_is_important_issue` is false; the vault wrapper
does discovery itself and normally passes `false`. An empty selection fails
with `no source notes selected for OKF export`.

## Rules worth pinning

- `slugify` collapses runs of `-` before the `--` rule, so a slug never
  contains `--` (Python's net behaviour).
- `heading_anchor` keeps `[a-z0-9-]` and every code point in `U+0080..U+FFFF`;
  astral code points are dropped.
- The `draft-contract` status alias is unreachable after the `-` to `_`
  replacement; only `draft_contract` maps to `draft`.
- Titles fall back from frontmatter `title` to the first H1 to the file stem; a
  whitespace-only H1 with two or more spaces counts as an (empty) H1 and falls
  through to the stem.
- Wikilink path parts are not stripped after the `#` split, exactly like
  Python.
- `Path(rel_path).stem` (title fallback) uses Windows semantics (both `/` and
  `\` separate components); `PurePosixPath` semantics apply everywhere else.
- Frontmatter values that Python stringifies with `str()` are rendered like
  Python for strings, booleans, `null`, integers, lists and objects; floats are
  `invalid_request`. The Decision Record delegation inherits the decision
  crate's type boundary (token fields must be strings or `null`), so a
  non-string `recorded_by`, `impact`, ... is `invalid_request` here where Python
  would coerce it with `str()`.

## Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
