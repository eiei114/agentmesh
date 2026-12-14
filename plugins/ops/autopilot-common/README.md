# Autopilot metadata helpers

This crate ports the metadata and issue-page scan portions of `autopilot_common.py`. It is
offline and read-only (no subprocess, network or file access); it does not run Multica or replace the Python caller.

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
| `is_metadata_limit_error` | optional `message` | `true` when the lower-cased text contains `metadata cannot exceed` or `metadata key limit`. |
| `parse_issue_list_payload` | `payload` | Decode one raw `issue list` payload to `{issues, has_more, total}`: a bare list has `has_more=false` and `total=len`; a dict with a non-list `issues` gives `[]`; a `total` that Python's `int()` rejects gives `null`; any other payload is an empty page with `total=0`. |
| `iter_issue_pages_bounded` | `pages`, optional `statuses`, `max_issues_scanned`, `metrics`, `early_stop_pages_fetched`, `early_stop_issues_collected` | Run the page loop over the supplied raw payloads (consumed in request order) and return `{issues, metrics, requests}`. `requests` lists the `{status, offset}` pairs the CLI would have been asked for. Missing or empty `statuses` is one unscoped pass labelled `all`; a supplied `metrics` object seeds the counters. The two `early_stop_*` fields express the predicate (either firing stops the scan with `early_stop_predicate`). Running out of `pages` is an `invalid_request` error, and rows must be JSON objects. |

The JSON boundary is `serde_json::Value`; Python-specific values such as
non-finite numbers and arbitrary-precision integers are not a lossless wire
format here; a `total` outside the signed 64-bit range reads as `null`. See [fixture regeneration](testdata/README.md).
