# Record Direct Lane run parity fixtures

The expected files are generated from the vault's `record-direct-lane-run.py`.
Each `<name>.input.json` is a stdio request with an `op` field; the generator
calls the matching Python function directly and writes `<name>.expected.json`.
It never runs a Multica command, never runs the agentmesh CLI (the module's
`validate_via_agentmesh` is not called), never runs the vault's `mise` pin and
writes only these expectation files.

From the repository root:

```sh
python plugins/ops/record-direct-lane-run/testdata/generate_expected.py
```

The generator imports `record-direct-lane-run.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. The script imports
`morning_news_common` from the vault's `scripts/` directory, so the vault
checkout must exist. No vault file is read as test input: every input is a
synthetic request.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: fake repo slugs, fake issue paths, no real
Multica id, agent name or vault path.

Python `ValueError` and `RuntimeError` become the kit's
`{"error": {"kind": "failed", "message": ...}}` document with the exact Python
text. `patch_source_issue` takes a file path in Python, so the generator passes
an in-memory path object and the real function sees the raw request text.

## Reused vault cases

From `test_record_direct_lane_run.py`:

| Vault test | Fixtures |
| --- | --- |
| `test_event_shape_is_allowlisted` | `event-shape-allowlisted` |
| `test_invalid_result_rejected` | `event-invalid-result` |
| `test_split_required_uses_own_code` | `event-result-split-required` |
| `test_patch_stamps_metadata_and_note` | `patch-stamps-metadata-and-note` |
| `test_patch_is_idempotent` | `patch-second-application-unchanged` |
| `test_patch_rejects_conflicting_work_owner` | `patch-owner-conflict-human` |
| `test_build_app_input_is_tool_neutral` | `app-input-tool-neutral` |
| `test_merge_overlays_canonical_line_under_envelope` | `merge-overlay-canonical-line` |
| `test_merge_rejects_result_mismatch` | `merge-result-type-mismatch` |

`test_append_writes_one_json_line_per_month_bucket` is a filesystem side effect
and stays with the wrapper; `month-key-*` covers `month_key` directly.

## Additional fixtures

- `event-*` and `app-input-*`: all three results, an invalid result (including
  Python `repr` quoting for apostrophes, double quotes, newlines and
  backslashes), each optional field alone and combined, empty strings and
  `null` omitted, Unicode and whitespace notes, and an App input with a result
  outside `RESULTS`.
- `month-key-*`: a normal timestamp, a short value, the empty string, exactly
  seven characters and full-width Unicode (code points, not bytes).
- `merge-*`: a line with and without `ledger_schema` (an existing `null` or
  empty value is kept), keys overwritten by the event, a non-object nested
  value kept shallow, a missing, non-string, `null`, object-valued, empty and
  invalid-JSON `line`, a mismatched `result_type`, and a missing or `null`
  `result_type` on both sides.
- `frontmatter-parse-*`: LF and CRLF, blank and whitespace-only lines,
  comments, lines without a colon, surrounding spaces, colons in values, quotes
  and inline comments kept, duplicate keys, the empty block `---\n---\n`,
  missing and unterminated delimiters, Python line breaks (`\v`, `\f`, `U+2028`,
  `U+0085`, lone `\r`) and the `U+001C` whitespace quirk.
- `frontmatter-update-*`: replacing an existing key, appending several keys in
  order, mixed replace and append, a duplicate existing key replaced only once,
  CRLF normalization, a trailing body kept verbatim, keys matched after trimming,
  a repeated update key and the three error messages.
- `body-note-*`: insertion after `## Notes` with content, after a bare heading,
  `## Notes archive` substring matching, only the first occurrence, appending a
  new section with trailing whitespace trimmed, empty and whitespace-only input,
  the idempotent hit returning the original CRLF text, CRLF normalization and
  Unicode.
- `patch-*`: each allowed `work_owner` (missing, empty, `multica`,
  `direct-session`), each conflict, optional `session_file`/`pr_url` order and
  omission, the `direct_run_at` date slice, a second application reporting
  `changed: false`, a second application with a new timestamp, CRLF input and
  the frontmatter error messages.

Requests outside the input shape (`invalid_request`) and the non-object
`payload.line` boundary have no Python output, so `tests/parity.rs` asserts them
directly.
