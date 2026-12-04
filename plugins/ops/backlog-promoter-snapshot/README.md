# Backlog Promoter snapshot helpers

This crate ports `backlog_promoter_snapshot_common.py`: the canonical snapshot
v0 contract every Backlog Promoter differential run compares against. It is
offline and pure. It never opens a file, runs Multica, or writes a snapshot; the
caller passes the bytes and writes the payload. See
`docs/backlog-promoter-snapshot-v0.md` for the contract and
[fixture regeneration](testdata/README.md) for the Python commands behind every
expected file.

## Why the byte spelling matters

`content_hash` is the `consumed_snapshot_hash` that
`agentmesh_shadow_precedence.py` compares for `snapshot_identity_mismatch`, and
`raw_file_sha256` distinguishes a canonical file from a pretty-printed one.
Both are asserted against digests the Python implementation produced, so a
canonicalisation change fails the suite instead of silently making every shadow
run report a false identity failure.

Canonical bytes are Python's
`json.dumps(ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)`:

- object keys sorted recursively, array order untouched;
- no whitespace, no trailing newline in the hashed payload;
- non-ASCII text stays literal UTF-8 (`雪` is three bytes, not `\u96ea`);
- control characters keep the `\t`, `\n`, `\r` short forms and lowercase
  `\u00XX` elsewhere.

## stdio

The binary reads one JSON request from stdin and writes one JSON result and a
newline. Success exits 0. A rejected snapshot is a handled failure: stdout is
`{"error": {"kind": "failed", "message": "..."}}` and the exit code is 1, with
the same message on stderr. A request that is not JSON or does not match the
input shape exits 2.

| `op` | Arguments | Result |
| --- | --- | --- |
| `canonical_json_bytes` | `value` | The canonical payload as text. |
| `sha256_hex` | `data` (UTF-8 text) | Lowercase SHA-256 hex of those bytes. |
| `content_hash` | `snapshot` | SHA-256 hex of the canonical bytes. |
| `raw_file_hash` | `data` (UTF-8 text) | SHA-256 hex of the bytes the caller read; the crate never opens the path. |
| `sort_issues` | `issues` (array of objects) | Stable sort by (status, identifier, id). |
| `sort_managed_projects` | `projects` (array of objects) | Stable sort by `project_key`. |
| `empty_limits` | optional `max_issues`, `max_bytes` | The five-field limits block. |
| `build_snapshot_skeleton` | `captured_at_utc`, `captured_at_jst`, `now_jst`, optional `max_issues`, `max_bytes` | An empty snapshot v0 document. |
| `apply_issue_limits` | `snapshot` | Sorted inventories, caps applied, `truncation_reason` recorded. |
| `validate_snapshot` | `snapshot`, optional `allow_error`, `allow_truncated` | The snapshot unchanged, or the rejection. |
| `load_snapshot_file` | `data` (file text), `snapshot_path`, optional `allow_error`, `allow_truncated` | `{"snapshot", "hash_meta"}` for the normalised document. |
| `write_canonical_snapshot` | `snapshot`, `snapshot_path` | `{"snapshot", "payload", "hash_meta"}`; the caller writes `payload`. |
| `issue_has_running_run` | `snapshot`, `issue_key` | Boolean, honoring the `has_active_or_queued_run` fallback. |
| `evidence_for_issue` | `snapshot`, `issue_id` | The frozen preflight row, or `null`. |

`hash_meta` carries `consumed_snapshot_hash`,
`consumed_snapshot_hash_mode: "content"`, `raw_file_sha256`, the verbatim
`snapshot_path` from the request, and `snapshot_schema_version`.
`write_canonical_snapshot` validates with `allow_error` and `allow_truncated`
like the Python producer, so a diagnostic capture can still be persisted;
selection re-validates what it loads.

## Known boundaries

The crate keeps Python's message texts for `validate_snapshot`, formatted the
way Python formats them: a string value is rendered with `repr`, so a wrong
version reads `unsupported snapshot_schema_version: 'nope'` and a missing one
reads `unsupported snapshot_schema_version: None`.

Deliberate divergences, none of which a snapshot v0 producer can reach:

- Floats: `serde_json` writes `1e20` where Python writes `1e+20`, and JSON
  integer `-0` arrives as `-0.0`. Snapshot v0 carries counts and timestamps as
  integers and strings, so no fixture uses exponent-form numbers.
- Integers wider than `i64`/`u64`: serde_json rejects the number, Python hashes
  it.
- `NaN`/`Infinity`: Python's `json.loads` accepts those literals, while
  serde_json cannot represent them, so the request or document is rejected
  rather than serialised into a hash; `allow_nan=False` is therefore structural
  here.
- `invalid snapshot JSON: ...` carries serde_json's parse message where Python
  carries CPython's.
- `py_repr` of a multi-key object follows this crate's sorted key order, and
  `py_repr` leaves Unicode format characters literal; Python follows the
  producer's insertion order and escapes a few of those code points.
- `apply_issue_limits` on a non-object `issues`/`limits` surface reports
  `... must be an array`/`... must be an object` where Python raises
  `TypeError`/`AttributeError`; `limits.max_issues` that is not an integer
  reports its own message instead of `ValueError`'s.
