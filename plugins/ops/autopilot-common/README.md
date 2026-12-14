# Autopilot metadata helpers

This crate ports the metadata-only portion of `autopilot_common.py`. It is
offline and read-only; it does not run Multica or replace the Python caller.

The stdio binary accepts one JSON object with `op` and the named arguments below.
It returns the operation's JSON result directly, for example `true` for
`{"op":"metadata","issue":{"metadata":{"ready":" true "}},"key":"ready"}`.

| `op` | Arguments | Result |
| --- | --- | --- |
| `parse_metadata_value` | `value` | Decode a boolean, quoted string, array, or object once; otherwise keep the value (blank strings become empty). |
| `metadata` | `issue`, `key`, optional `default` (null if omitted) | Read a key from a native or packed map, honoring one object-valued `issue` wrapper. A missing key in a usable map decodes the default; a missing or unusable map returns the default unchanged. |
| `as_list` | `value` | Keep arrays, turn null and blank/`[]` text into an empty array, and put other values in a singleton array (trimming strings, not decoding them). |
| `issue_metadata_map` | `issue` | Return the unmodified top-level native map or `{}`. |
| `count_metadata_items` | `issue` | Count keys in that map. |
| `metadata_keys_to_add` | `issue`, `keys` | Return absent candidates in order, preserving duplicates. |
| `metadata_headroom` | `issue`, `keys_to_add` | Return 50 minus native keys and absent candidates. The result can be negative. |

The JSON boundary is `serde_json::Value`; Python-specific values such as
non-finite numbers and arbitrary-precision integers are not a lossless wire
format here. See [fixture regeneration](testdata/README.md).
