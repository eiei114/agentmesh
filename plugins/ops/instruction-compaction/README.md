# Instruction compaction

This crate ports the decision surface of `compact-multica-agent-instructions.py`:
the marker surgery, the golden-hash gate and the target filter. Python remains
authoritative until a separate owner decision switches a controller.

Ported: `OLD_PRODUCTIVE_MARKER`, `OLD_PRODUCTIVE_SHA256`,
`NEW_PRODUCTIVE_MARKER`, `CompactionError`, `sha256_text`, `normalize`,
`replace_between`, `replace_productive_block`, `compact_instructions`,
`validate_compacted_output` and `select_targets`.

Not ported, and never part of this crate: reading policy or brief files, the
Multica CLI calls, `apply_plan`, `update_instructions`, `atomic_write*`,
`restore_snapshot` and `main`. The crate opens no file, runs no command, reaches
no network and keeps no state.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `sha256_text` | `text` | lowercase hex SHA-256 of the UTF-8 bytes |
| `normalize` | `text` | `\r\n` to `\n`, then `strip()` |
| `replace_between` | `text`, `start_marker`, `end_marker`, `replacement` | the new text |
| `replace_productive_block` | `text`, `productive_brief` | the new text |
| `compact_instructions` | `source`, `productive_brief`, `pr_brief` | the compacted text |
| `validate_compacted_output` | `target` (object), `compacted`, `agent_id` | the after-hash |
| `select_targets` | `targets` (array of objects), `include_ids`, `exclude_ids` | the selected targets, in policy order |

A successful operation returns the bare value the Python function returns. A
`CompactionError` is a normal result with the Python message:

```json
{"ok": false, "error_code": "compaction", "error": "<message>"}
```

A request that is not an object, has an unknown `op`, or has a field of the
wrong type returns `{"error": {"kind": "invalid_request", "message": ...}}`.
