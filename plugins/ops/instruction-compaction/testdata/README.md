# Instruction compaction parity fixtures

The expected files are generated from the vault's
`compact-multica-agent-instructions.py`. Each `<name>.input.json` is a stdio
request with an `op` field (`sha256_text`, `normalize`, `replace_between`,
`replace_productive_block`, `compact_instructions`, `validate_compacted_output`
or `select_targets`); the generator calls the matching Python function directly
and writes `<name>.expected.json`. A `CompactionError` is written as
`{"ok": false, "error_code": "compaction", "error": "<message>"}`. The generator
never runs a Multica command, never reads the instruction policy file and
writes only these expectation files.

From the repository root:

```sh
python plugins/ops/instruction-compaction/testdata/generate_expected.py
```

The generator imports `compact-multica-agent-instructions.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: a small instruction document that carries
the retired sections and the v1 productive block, brief texts inline, and
placeholder agent ids. No real agent id, vault path or live instruction text
appears in them.

## Reused vault cases

Taken from `test_compact_multica_agent_instructions.py`. The tests that shell
out to Multica or touch files (`update_instructions`, `apply_plan`, restore and
the output-path guard) stay in Python and have no fixture.

| Vault test | Fixtures |
| --- | --- |
| `test_replaces_exact_productive_block` | `compact-productive-block-only` |
| `test_preserves_ios_suffix_after_common_block` | `compact-preserves-media-suffix` |
| `test_changed_common_block_fails_closed` | `compact-changed-block-fails-closed` |
| `test_pr_and_extension_blocks_are_removed_between_known_boundaries` | `compact-pr-and-extension-blocks` |
| `test_golden_hash_and_domain_markers_are_both_required` | `validate-accepts-golden-output`, `validate-missing-marker`, `validate-hash-mismatch` |

## Additional fixtures

- Compaction: `compact-fully-retired-document` (all four retired sections and
  the v1 block), `compact-already-v2-early-return`,
  `compact-v2-and-v1-both-present`, `compact-crlf-line-endings`,
  `compact-missing-old-marker`, `compact-start-without-boundary-operational`,
  `compact-start-without-boundary-pr-link`,
  `compact-block-mutated-with-media-suffix`, `compact-empty-source` and
  `compact-unicode-whitespace-trimmed` (Python `strip()` whitespace).
- Marker surgery: `replace-between-*` pin a missing start, deletion by empty
  replacement, a stripped replacement, a dropped empty prefix, a boundary that
  occurs before the start, the missing-boundary error and its quoted `repr`.
- Hash gate: `productive-block-accepted`,
  `productive-block-accepted-with-trailing-blanks`, `productive-block-mutated`
  and `productive-block-marker-missing`.
- Validation: `validate-hash-absent`, `validate-required-markers-*` (absent,
  empty, not a list, empty marker, non-string marker),
  `validate-first-missing-marker-reported` and
  `validate-hash-checked-before-markers`.
- Target filter: `select-*` cover no filter, include only, exclude only, both
  (error, checked before the unknown-id check), unknown include and exclude,
  the first unknown id in sorted order, an empty selection, empty targets,
  duplicate ids and a target without `agent_id`.
- `sha256-*` and `normalize-*` pin the hash and the `\r\n` handling (a lone
  `\r` is kept).
