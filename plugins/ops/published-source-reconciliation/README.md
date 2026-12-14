# Published-source reconciliation guards

Port of the deterministic guard chain in the vault's
`published-source-reconciliation.py`. That module answers one question for an
already merged SDK source: is there exact, consumed-publication evidence for
closing it? Python stays the authority; this crate is a library plus a stdio
binary that reads no receipt, ledger or authority file, shells out to nothing,
writes nothing, and never publishes, grants merge permission, creates a ledger
or authorizes an OPEN PR. A reason is a refusal, never an authorization.

The binary reads one JSON request to EOF and emits one JSON result. `operation`
selects the ported function and defaults to `guard_reason`.

| `operation` | Request | Result |
| --- | --- | --- |
| `guard_reason` | `issue`, `prs`, `receipt`, `ledger` | a reason string, or `null` |
| `ledger_reason` | `source_id`, `head`, `ledger` | a reason string, or `null` |
| `digest` | `value` | the canonical SHA-256 hex digest |
| `all_merged` | `prs` | `true` when every PR is `MERGED` and `merged` |

Nothing is read from disk, so every input the Python functions would have loaded
is in the request:

- `issue` is the source Issue document as `multica issue get` returns it, with
  `metadata` either as an object or as a string-encoded map. `id` and
  `project_id` are read from the same document.
- `prs` is the source's pull-request list.
- `receipt` is `{"available": <bool>, "document": <value>}` for
  `Registry/consumed-publications/<source>.json`. `available: false` is the
  Python `consumed_publication_receipt_unavailable` (symlink, not a regular
  file, over 32 KiB, unreadable, not JSON); an available document that is not an
  object is a mismatch.
- `ledger` is the canonical `verified-delivery.jsonl` with the facts the Python
  wrapper takes from the filesystem:

  | field | Python source |
  | --- | --- |
  | `available` | regular, non-symlink file with `0 < size <= 16 MiB` |
  | `writable` | `os.access(<file>, W_OK)` and `os.access(<dir>, W_OK)` |
  | `text` | the decoded UTF-8 contents; `null` when the bytes were not UTF-8 |
  | `host` | `socket.gethostname()` |
  | `path` | `str(<ledger path>.resolve())` |
  | `authority` | `{"available", "document"}` for `verified-delivery-authority.json` |

`digest` reproduces `json.dumps(value, sort_keys=True, separators=(",", ":"),
ensure_ascii=False)` before the hash. `python_parity` covers key reordering and
non-ASCII values.

Reasons come out in the Python order: `consumed_publication_receipt_invalid`,
`_unavailable`, `_mismatch`, `_source_scope_mismatch`,
`_not_exactly_one_merged_pr`, `_pr_identity_mismatch`, `_quality_unverified`,
then the ledger chain: `canonical_delivery_ledger_unavailable`, `_readonly`,
`_authority_unavailable`, `_owner_mismatch`, `_continuity_mismatch`, `_invalid`,
`_source_conflict`. The scope opt-in is deliberately narrower than ordinary
managed delivery: `delivery_review_only: true`, `merge_authorized: false`, a
truthy `sdk_wave_id` and `sdk_stage` in `baseline`/`downstream`.

```bash
cargo run -q -p agentmesh-ops-published-source-reconciliation \
  < plugins/ops/published-source-reconciliation/testdata/valid-merged.input.json
```

## Request boundary

- The port keeps Python's value semantics where they decide a reason: a boolean
  is accepted where `True == 1` is (receipt `schema_version`), `null` and a
  missing key are the same `None`, `str(value)` matching applies to `head`,
  `merge_commit` and a ledger row's `sha`, and a `link_state` matches `merged`
  only as a string.
- A ledger row timestamp must be offset-bearing, because Python treats
  `datetime.fromisoformat(...).tzinfo is None` as an invalid row. The accepted
  form is the one the ledger writes,
  `YYYY-MM-DD[T ]HH:MM[:SS[.ffffff]]` plus `Z` or `±HH[:MM[:SS]]` / `±HHMM[SS]`.
  The day must exist in that month (`2026-02-30` and `2025-02-29` are invalid,
  `2024-02-29` is not), and only the uppercase `Z` counts: Python replaces just
  `"Z"`, so a lowercase `z` is a `ValueError` and an invalid row.
- Forms `fromisoformat` also takes but the ledger never writes read as invalid
  here, which refuses rather than allows: the basic `20261026T100000+0000`
  form, an ISO week date, any single-character date/time separator other than
  `T`, `t` or a space (`2026-10-26X10:00:00+00:00`), an hour-only time
  (`T10+00:00`), `24:00:00`, an offset minute of `60`, an offset with more than
  six digits, and a comma fraction (`10:00:00,5`). A trailing blank after the
  offset is rejected on both sides.
- Blank-text checks use Python's whitespace set. `str.isspace()` is the Unicode
  `White_Space` property plus `U+001C`-`U+001F`, so `approval_ref` holding only
  `\u001c` or `\u001f` is blank, and `parse_metadata_value` strips those
  characters before it reads `true`/`false`/JSON.
- `digest` matches Python for the strings, integers, booleans, `null` and
  ordinary magnitudes a receipt carries. Float formatting and integer
  magnitudes beyond 64 bits differ from Python; neither appears in a receipt.
- A request that does not match the shape above (not an object, a non-object
  `issue`, `prs` entries that are not objects, non-boolean `available` /
  `writable`, non-string `text` / `host` / `path`) is `invalid_request` with
  exit 2. Python raises on the same inputs.
