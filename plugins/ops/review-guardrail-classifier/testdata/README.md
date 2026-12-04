# Review guardrail classifier parity fixtures

The expected files are generated from the vault's `review_guardrails.py`. Each
`<name>.input.json` is a stdio request with an `op` field
(`normalize_finding_text`, `classify_guardrail`, `evidence_id` or
`build_evidence_record`); the generator imports the module and calls the
matching function directly, then writes `<name>.expected.json`. It never runs a
Multica command, never runs the vault's `mise` pin and reads no vault data.

From the repository root:

```sh
python plugins/ops/review-guardrail-classifier/testdata/generate_expected.py
```

The generator reads `review_guardrails.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The input files are hand-authored and committed; only the expected files are
regenerated. Every input is synthetic — no real repository, PR URL, issue key or
captured CodeRabbit comment body appears in them.

## Reused vault cases

| Vault test | Fixtures |
| --- | --- |
| `test_classifier_maps_representative_findings` | `classify-g01-release-state` … `classify-g11-docs-contract` |
| `test_classifier_strips_coderabbit_header_only_titles` | `classify-coderabbit-header-only-title` |
| `test_classifier_strips_multisegment_coderabbit_headers` | `classify-multisegment-coderabbit-header` |
| `test_classifier_strips_broken_coderabbit_html_tags` | `classify-broken-coderabbit-html-tags` |
| `test_classifier_maps_mojibake_and_encoding_findings` | `classify-mojibake-encoding` |
| `test_classifier_uses_path_hints_when_title_is_truncated` | `classify-path-hint-when-title-truncated` |
| `test_classifier_maps_non_ascii_path_findings` | `classify-non-ascii-path-finding` |
| `test_classifier_covers_bounded_historical_title_shapes` | `classify-historical-*` |
| `test_immediate_risk_does_not_wait_for_threshold` | `classify-immediate-risk-without-threshold` |
| `test_evidence_recorder_deduplicates_across_runs` (record shape) | `record-schema-mismatch` |

The rest of `test_review_guardrail_automation.py` covers the recorder, the
registry report and the backfill/reclassify scripts, which stay in the vault and
have no fixture here.

## Additional fixtures

Branches the vault tests do not reach:

- `classify-header-emoji-prefix-repeats` — a header whose emoji and emoji
  variant selectors repeat on both sides of the `|`.
- `classify-truncated-details-summary-only` — a `<details <summary` fragment
  with no closing `>`; once the header and the fragment are stripped nothing is
  left, so it pins the `unclassified` fallback.
- `classify-tie-lowest-table-index-wins` — `version` (G1) and `fallback` (G5)
  each match once, so the lower table index decides.
- `classify-path-hint-tests-without-term-match` and
  `classify-path-hint-workflow-without-term-match` — no term matches, so the
  path hints decide.
- `classify-unclassified-fallback` — no term and no path hint.
- `classify-immediate-risk-and-guardrail` — an immediate-risk term alongside a
  guardrail term.
- `classify-empty-html-tag-schema` and `classify-empty-html-tag-fallback` — the
  `<>` in `<[^>]+>` needs at least one non-`>` character, so `<>` survives
  normalization and its neighbour decides the key (`schema` → G3, `fallback` →
  G5) instead of the finding collapsing to `unclassified`.
- `normalize-empty-html-tag-is-not-a-tag` — `<>x>` keeps its body while a real
  `<b>bold</b>` is still stripped.
- `normalize-heading-dash-run-requires-three` — `---+` needs three hyphens, so
  `--json` and `--flag` keep both hyphens while `a---b` still collapses.
- `normalize-*` — one fixture per normalization stage, including the
  `Repository:` / `Length of output:` / `-------` prefix, `script executed:` and
  `web query:` strips, a single hyphen that must survive `---+`, duplicate part
  collapsing, the `" -|"` trim and non-ASCII text.
- `evidence-id-*` — a full identity, a record with missing fields, an empty
  record, a numeric `comment_id` and a non-ASCII title.
- `record-*` — the category fallback to `classification`, an empty finding, a
  path hint that decides the record, and a record whose non-ASCII `title` and
  `repo` make `evidence_id` hash literal UTF-8 bytes rather than `\u` escapes.
