# agentmesh-ops-review-thread-common

Read-only Python port. Feed one JSON request to the binary on stdin; stdout is
one JSON result (or an ops-kit error document). The available operations are:

| `op` | Other request fields | Result |
| --- | --- | --- |
| `bot_thread` | `thread` (object) | Whether the comment inventory is nonempty, unpaginated, and exclusively from recognized bot authors |
| `native_verdicts` | `output` (reviewer output; nonstrings return `[]`) | First 12 marked JSON objects, in order, or `[]` if output exceeds 128 KiB in UTF-8 |
| `digest` | `value` (JSON) | SHA-256 hex of compact, key-sorted UTF-8 JSON in Python's format |
| `fingerprint` | `thread`, `head` (JSON) | Digest of `{"head": head, "thread": thread}` |

Only standard JSON is supported on the wire; malformed thread shapes do not
qualify as bot-only. Use `handle_json` for hashing JSON text with integers
outside the `serde_json::Value` integer range. Verdict rows are decoded into
`Value`, with its standard JSON number and nesting limits. Parsed objects are
data, not evidence of approval or
permission to resolve anything. The port does not fetch or resolve threads,
and does not replace the Python controller.
