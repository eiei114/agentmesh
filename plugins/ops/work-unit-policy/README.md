# Work-unit policy

This crate ports `work_unit_policy.py`: the deterministic gate that stops the
Todo Runner starting a mixed-scope work unit, and the compact terminal
telemetry the metrics recorder loads. Python remains authoritative until a
separate owner decision switches the controller.

Ported:

- `IMPLEMENTATION_KINDS`, `BROAD_QA_PATTERNS`, `EVIDENCE_DOC_PATTERNS`,
  `RESEARCH_PATTERNS`, `IMPLEMENTATION_PATTERNS`, `BROAD_QA_PATTERNS_JA`,
  `EVIDENCE_DOC_PATTERNS_JA`, `RESEARCH_PATTERNS_JA`,
  `IMPLEMENTATION_PATTERNS_JA`, `TERMINAL_MARKERS` and
  `ALLOWED_WORK_UNIT_KINDS`, with the module's order;
- `_issue_text_for_classification`, `evaluate_work_unit_admission`,
  `_parse_terminal_value` and `normalize_work_unit_terminal`.

Shadow wiring, the Todo Runner call site, ledger writes and
`record-autopilot-metrics.py` stay in the vault.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `evaluate_work_unit_admission` | `issue` (object) | the decision document |
| `normalize_work_unit_terminal` | `payload` (object) | the allowlisted terminal fields |

Field names match the Python dict keys, so a shadow comparison is a plain JSON
comparison. A request that is not an object, an unknown `op`, a missing
`issue`/`payload`, or one of those fields not being an object returns
`{"error": {"kind": "invalid_request", "message": ...}}`.

## Admission

`issue` is the Multica issue record: `title`, `description` and `metadata`
(`task_kind`, `work_unit_override`, `work_unit_override_reason`).

Classification text is the title plus the description with two
controller-generated blocks removed, exactly as `_issue_text_for_classification`
does:

- a leading YAML frontmatter block (`---` … the next `\n---`) is dropped before
  matching, so an import's `source_prd: …/Research/…` path cannot trigger
  `research`;
- the `<!-- review-lessons:start -->` … `<!-- review-lessons:end -->` hint block
  is removed, so an injected prevention hint cannot trigger
  `research`/`evidence_docs`.

Both strips are load-bearing, not cosmetic: without them the same request is
rejected. `testdata/admission-review-lessons-hint-would-classify` and
`testdata/admission-frontmatter-research-path-not-stripped-would-reject` carry
blocks that only those strips keep out of the decision.

The English sets match title plus body. The Japanese sets match the **title
only**: live issue bodies are dominated by out-of-scope declarations
(`認証・課金・quota 調査 — 対象外`), source citations and quoted prior decisions,
so body matching over-blocked (measured 2026-11-05: 3 of 3 flagged issues were
false positives). A port that matched the body would silently over-block; pin
that case before trusting the build.

`categories` follows detection order: `implementation`, `broad_qa`,
`evidence_docs`, `research`. `reason` is `single_work_unit`,
`mixed_work_unit_scope`, `override`, or `work_unit_override_reason_missing`
(when `work_unit_override` is exactly `true` and the trimmed reason is empty).
`suggested_slices` is filtered from the module's fixed
`research → implementation → focused_qa → regression_batch → aggregate_docs`
order.

## Terminal normalization

The payload is the controller's run result. The first present key of
`work_unit_terminal`, `terminal_result`, `task_split_required` or `task_stalled`
that yields a dict wins: a dict is taken as is, otherwise a string is trimmed,
capped at 16 384 code points, an optional `TASK_SPLIT_REQUIRED_JSON:` /
`TASK_STALLED_JSON:` prefix is stripped, and the remainder must parse as a JSON
object. An unparseable value moves on to the next key, and no structured
terminal with none of `work_unit_kind`, `work_unit_override`,
`run_duration_seconds`, `duration_seconds` or `message_count` in the payload
returns `{}`.

The projection keeps only the allowlisted fields, drops `None`/empty values, and
never copies free text: `work_unit_terminal_signal` (`split_required`,
`stalled`, `completed`), `work_unit_kind` (filtered by
`ALLOWED_WORK_UNIT_KINDS`), `work_unit_override`, `run_duration_seconds`,
`message_count`, `productive_event_count`, `nonproductive_cycle_count`,
`hypothesis_attempt_count`, `split_slice_count` and `stall_reason_code`
(trimmed, cut at 80 code points). Counts are `int()` with the result clamped at
zero, and `split_slice_count` is the length of `ordered_slices` /
`suggested_slices` when either is a non-empty list.

## Differences recorded

- Patterns keep the module's strings and are compiled with `(?i)`, Python's
  `re.IGNORECASE`. Both engines use Unicode simple case folding; an exotic
  letter whose folding differs is not expected in an issue title.
- Python's `str.strip()` is reproduced including `\x1c`-`\x1f`, which Rust's
  `char::is_whitespace` omits, and its `[:80]` / `len(...)` limits count code
  points rather than bytes.
- A `title`, `description` or `task_kind` that is not a string is stringified
  best effort. Integers and booleans match Python exactly; a float exponent
  form or a nested container's `repr` is not guaranteed to. Multica issue
  records always carry strings here.
- `int()` accepts base-10 ASCII digits with an optional sign and single inner
  underscores, as Python does. Non-ASCII decimal digits are rejected, and an
  integer beyond `i64` saturates instead of growing.

The library and binary are pure: no file, shell, network, Multica or Git access.
