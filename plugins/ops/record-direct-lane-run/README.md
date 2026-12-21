# Record Direct Lane run

This crate ports the pure core of `record-direct-lane-run.py`: the builders,
parsers, merger and text transforms that record one Direct Session Lane run.
Python remains authoritative until a separate owner decision switches the
controller.

Ported: `RESULTS`, `NOTE_PREFIX`, `APP_INPUT_SCHEMA_VERSION`, `month_key`,
`build_direct_lane_event`, `build_agentmesh_record_input`,
`merge_app_line_into_event`, `parse_frontmatter`, `update_frontmatter_scalars`,
`_append_body_note` and the text transform of `patch_source_issue`.

Not ported, and left to the vault wrapper: `validate_via_agentmesh` (the
agentmesh CLI subprocess), `append_feedback_event` (the month-bucket append),
the issue file read/write in `patch_source_issue`, `main`, `now_ts`,
`_utf8_stdout`, `DEFAULT_PRODUCT_REPO` and `VAULT_ROOT`. The crate reads no
file, clock or environment variable and starts no process, so the wrapper
supplies an explicit ISO `ts`.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. Optional
string fields may be absent or `null`; an empty string is falsy like in Python.

| Operation | Request fields | Result |
| --- | --- | --- |
| `build_direct_lane_event` | `repo`, `source_issue`, `result`, `ts`; optional `scope_key`, `pr_url`, `session_file`, `note` | the allowlisted event object |
| `month_key` | `ts_text` | `{"month_key"}` (`ts_text[:7]` by code points) |
| `build_agentmesh_record_input` | `result`, `ts`; optional `scope_key`, `pr_url`, `session_file`, `note` | the `lane-run-ledger-input.v0` App input |
| `merge_app_line_into_event` | `event` (object), `payload` (object) | the merged event object |
| `parse_frontmatter` | `text` | `{"metadata"}` |
| `update_frontmatter_scalars` | `text`, `updates` (ordered `[key, value]` string pairs) | `{"text"}` |
| `append_body_note` | `text`, `note_line` | `{"text"}` |
| `patch_source_issue` | `text`, `result`, `ts`; optional `pr_url`, `session_file` | `{"changed", "text"}` |

A request that is not an object, an unknown `op`, a missing or mistyped field
(including a missing, empty or non-string `ts`) or a malformed `updates` pair
returns `{"error": {"kind": "invalid_request", "message": ...}}`. The Python
`ValueError`/`RuntimeError` messages return `{"error": {"kind": "failed",
"message": ...}}` with the exact Python text.

## Behavior worth knowing

- `build_direct_lane_event` rejects a `result` outside `done`,
  `split_required` and `blocked`; `build_agentmesh_record_input` and
  `patch_source_issue` do not validate it, like Python.
- `merge_app_line_into_event` starts from the App line, overlays every event
  field (the event wins, shallow) and adds `ledger_schema` only when the key is
  absent. A `payload.line` that is missing, not text, invalid JSON or not a
  JSON object fails with `agentmesh payload.line missing or invalid`; the
  not-an-object case is a documented boundary (Python raises an uncaught
  `AttributeError`). A different `result_type` fails with
  `agentmesh payload result_type disagrees with vault event`.
- Frontmatter handling keeps the module's quirks: CRLF is normalized, an
  immediately closed `---\n---\n` block is `unterminated`, quotes and inline
  comments stay in values, and a later duplicate key overwrites an earlier one
  when parsing but only the first occurrence is replaced when updating. Python
  whitespace and `splitlines()` rules are reproduced.
- `append_body_note` returns the original input, CRLF included, when the note
  is already present. `## Notes` matches as a plain substring, so
  `## Notes archive` counts.
- `patch_source_issue` refuses a `work_owner` other than empty, `multica` or
  `direct-session`. It works on the raw text it is given; Python's file read
  translates CRLF first, so a wrapper that reads with `Path.read_text` never
  hands this operation CRLF text.
- JSON text is parsed by `serde_json`, which rejects the non-standard `NaN` and
  `Infinity` tokens that Python's `json.loads` accepts.

## Tests

`tests/parity.rs` checks every fixture in `testdata/` against the Python
output and pins the event allowlist, note format, App input shape, merge
precedence, frontmatter quirks, the `work_owner` guard and the patch note text.
See `testdata/README.md` for the generation command.
