# OKF PoC exporter parity fixtures

The expected files are generated from the vault's `okf_poc_exporter.py` (which
imports the sibling `okf_decision_contract.py`). Each `<name>.input.json` is a
stdio request with an `op` field; the generator calls the matching Python
function and writes `<name>.expected.json`. An `ExportError` is written as the
kit's `{"error": {"kind": "failed", "message": ...}}` document (so is the
`ValueError` Python raises for a path without a name). The file-shaped Python
functions (`load_contract`, `note_from_path`, `export_bundle`,
`normalized_bundle_hash`) run against a temporary directory that holds only the
request's synthetic text. The generator never runs a Multica command, never
runs the vault's `mise` pin and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/okf-poc-exporter/testdata/generate_expected.py
```

The generator imports `okf_poc_exporter.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. Every input is a
synthetic request; no real issue id, vault path or secret appears in them. The
input files are hand-authored and committed; only the expected files are
regenerated. The expected files were produced with Python 3.14 on Windows,
where `os.path.relpath` compares path components case-insensitively and
`Path(rel_path).stem` splits on both `/` and `\`; the port reproduces both.

## Fixture families

| Prefix | Operation | What it pins |
| --- | --- | --- |
| `contract-` | `load_contract` | fence detection, `yml`/`yaml`, quoted globs, missing include/exclude, vocabulary defaults and overrides, section termination, BOM/CRLF |
| `glob-`, `excluded-`, `allowed-` | `path_matches`, `is_excluded`, `is_allowed` | `**` zero/many segments, `*`, `?`, `[seq]`, `[!seq]`, case-insensitive exclude, backslashes |
| `scalar-` | `parse_scalar` | every scalar type and the unbalanced-bracket/quote error |
| `frontmatter-` | `parse_frontmatter` | CRLF, missing closing fence, indented lists and nested lines, every malformed-frontmatter message, body newline restoration |
| `infer-type-` | `infer_type` | every rule and their order, tags, approved design, backslash paths |
| `status-` | `normalize_status` | aliases, defaults per type, non-string values |
| `slugify-` | `slugify` | spaces, slashes, dots, underscores, dashes, non-ASCII, empty |
| `anchor-`, `rel-link-`, `yaml-quote-`, `yaml-list-` | `heading_anchor`, `markdown_rel_link`, `yaml_quote`, `yaml_list` | non-ASCII headings, percent-encoding, quoting, indentation |
| `note-` | `note_from_text` | titles, tags, BOM/CRLF, every allowlist branch, Decision metadata delegation and the `invalid Decision Record metadata` errors |
| `wikilink-` | `convert_wikilinks` | alias, heading, self anchor, path and stem resolution, ambiguous stem, unresolved, escaped brackets, percent-encoded targets |
| `plan-` | `plan_bundle` | rendered files, sorted output, duplicate sources, error order, Decision exports, the non-`includes` issue filter, output-name collisions, `generated_at`-independent hash |
| `render-note-`, `render-index-`, `render-log-` | `render_exported_note`, `render_index`, `render_log` | line-for-line output |
| `normalize-file-`, `bundle-hash-` | `normalize_bundle_file`, `normalized_bundle_hash` | `generated_at` normalization, line separators, trailing newline, order dependence |
| `important-` | `source_is_important_issue` | every key and status |

## Reused vault cases

| Vault test (`test_okf_poc_exporter.py`) | Fixture |
| --- | --- |
| `test_frontmatter_wikilink_hash_and_path_escape` | `plan-frontmatter-wikilink-hash-and-path-escape` |
| `test_excluded_path_fails_closed` | `note-excluded-memo`, `plan-excluded-source-error` |
| `test_malformed_frontmatter_fails_closed` | `note-malformed-frontmatter-unterminated-scalar`, `plan-malformed-frontmatter-error` |
| `test_repeatability_ignores_only_generated_at_and_sources_unchanged` | `plan-repeatability-first`, `plan-repeatability-second` (equal `normalized_bundle_hash`, asserted in `tests/parity.rs`) |
| `test_unallowlisted_path_fails_closed` | `note-outside-allowlist`, `plan-not-allowlisted-source-error` |
| `test_decision_contract_section_does_not_leak_into_status_vocabulary` | `contract-vault-test-contract`, `contract-decision-section-terminates-status-vocabulary` |
| `test_auto_adopted_decision_metadata_is_exported` | `note-decision-auto-adopted`, `plan-decision-metadata-exports` |
| `test_candidate_decision_metadata_remains_non_serving` | `note-decision-candidate`, `plan-decision-metadata-exports` |
| `test_legacy_decision_without_refs_exports_valid_empty_lists` | `note-decision-minimal`, `plan-decision-metadata-exports` |
