# Operator note common parity fixtures

The expected files are generated from the vault's `operator_note_common.py`.
Each `<name>.input.json` is a stdio request with an `op` field; the generator
calls the matching Python function directly and writes `<name>.expected.json`.
Side effects are replaced by recorders (no Multica command, temp file or clock
read), and Python exceptions are written as
`{"error": {"kind": "failed", "message": ...}}`.

From the repository root:

```sh
python plugins/ops/operator-note-common/testdata/generate_expected.py
```

The generator imports `operator_note_common.py` (and its sibling
`windows_subprocess.py`) from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: no real issue id, agent id or vault path.

## Reused vault cases

| Vault test (`test_operator_note.py`) | Fixtures |
| --- | --- |
| `test_visible_comment_blocked_for_assigned_issue` | `visible-blocked-for-assigned-issue` |
| `test_visible_comment_allowed_after_unassign_first` | `visible-allowed-after-unassign-first` |
| `test_visible_comment_allowed_without_assignee` | `visible-allowed-without-assignee` |
| `test_format_visible_comment_marks_non_triggering` | `format-marks-non-triggering` |

## Additional fixtures

- `has-assignee-*` and `visible-*`: missing, blank, numeric, falsy and Unicode
  whitespace assignees.
- `format-*`: every note kind, body stripping, `extra_lines` order, empty or
  null `extra_lines`.
- `metadata-*`: fixed key order, extra metadata order, duplicate keys.
- `runs-*`: the three non-terminal statuses, terminal/unknown/missing status,
  missing/empty/numeric IDs, order and malformed entries.
- `apply-*` and `plan-*`: each note kind, every invalid kind, visible-comment
  refusal, `unassign_first` with and without assignee, metadata-only mode,
  `operator_note_previous_assignee` ordering and `setdefault`, issue key and ID
  derivation.
