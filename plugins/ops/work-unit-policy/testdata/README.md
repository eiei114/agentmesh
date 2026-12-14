# Work-unit policy parity fixtures

The expected files are generated from the vault's `work_unit_policy.py`. Each
`<name>.input.json` is a stdio request with an `op` field
(`evaluate_work_unit_admission` or `normalize_work_unit_terminal`); the
generator calls the matching Python function directly and writes
`<name>.expected.json`. It never runs a Multica command, never runs the vault's
`mise` pin and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/work-unit-policy/testdata/generate_expected.py
```

The generator imports `work_unit_policy.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. It needs no vault files:
every input is a synthetic request.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic — no real issue id, agent name, vault path or
recorded Multica payload appears in them.

## Reused vault cases

Every case in the vault's `test_work_unit_policy.py` that does not shell out is
carried here. Two of those tests assert twice, so they have two fixtures:

| Vault test | Fixtures |
| --- | --- |
| `test_rejects_implementation_plus_broad_qa_and_docs` | `admission-implementation-plus-broad-qa-and-docs` |
| `test_override_requires_reason` | `admission-override-reason-missing`, `admission-override-with-reason` |
| `test_narrow_implementation_is_allowed` | `admission-narrow-implementation-allowed` |
| `test_japanese_implementation_plus_research_is_rejected` | `admission-japanese-implementation-plus-research` |
| `test_japanese_implementation_plus_broad_qa_is_rejected` | `admission-japanese-implementation-plus-broad-qa` |
| `test_japanese_body_declarations_do_not_create_scope` | `admission-japanese-body-declarations-ignored` |
| `test_japanese_narrow_implementation_stays_allowed` | `admission-japanese-narrow-implementation-allowed` |
| `test_review_lessons_hint_block_does_not_trigger_research` | `admission-review-lessons-hint-ignored` |
| `test_import_frontmatter_research_path_does_not_trigger_research` | `admission-import-frontmatter-path-ignored` |
| `test_normalizes_split_terminal_without_free_text` | `terminal-split-without-free-text` |
| `test_normalizes_stall_and_rejects_oversized_text` | `terminal-stall-signal`, `terminal-oversized-text-rejected` |

The two remaining vault tests are out of scope, because they shell out to
`record-autopilot-metrics.py` and assert on the ledger event it emits:
`test_metrics_recorder_persists_allowlisted_terminal_fields` and
`test_metrics_recorder_still_classifies_explicit_failed_run`. That recorder
stays in the vault; this crate only produces the terminal projection it reads.

## Additional fixtures

Beyond the reused vault cases:

- `admission-review-lessons-hint-would-classify` and
  `admission-frontmatter-research-path-not-stripped-would-reject` carry a
  generated block that `research`/`evidence_docs` would match, so a port that
  forgot to strip it fails parity instead of silently over-blocking.
- `admission-english-research-in-body` pins that the English sets still read the
  body while the Japanese sets do not.
- `admission-empty-issue`, `admission-metadata-not-an-object`,
  `admission-task-kind-trimmed-and-lowered`,
  `admission-override-string-is-not-true` (a string `"true"` is not Python's
  `is True`), `admission-japanese-evidence-docs-title` and
  `admission-no-metadata-no-patterns` cover the decision branches.
- `terminal-missing-everything`, `terminal-empty-object-terminal`,
  `terminal-payload-count-keys-without-terminal`,
  `terminal-duration-seconds-fallback`, `terminal-completed-signal`,
  `terminal-unallowed-kind-dropped`,
  `terminal-negative-and-unparsable-counts`, `terminal-slices-from-suggested`,
  `terminal-ordered-slices-not-a-list`, `terminal-empty-slices-fall-through`,
  `terminal-stall-reason-truncated`, `terminal-marker-prefix-stripped`,
  `terminal-falls-through-unparsable-key`, `terminal-signal-non-string` and
  `terminal-normalized-name-in-signal` cover the terminal branches. The
  oversized fixture is the vault's `"x" * 20_000`, which is over the 16 384
  code-point cap.
