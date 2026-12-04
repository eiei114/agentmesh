# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash:

```bash
python plugins/ops/backlog-promoter-snapshot/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/backlog_promoter_snapshot_common.py"
cargo test -p agentmesh-ops-backlog-promoter-snapshot --test parity
```

The generator imports only `backlog_promoter_snapshot_common.py` (by path, with
`importlib`, so no controller, selector or Multica call runs) and writes one
`.input.json`/`.expected.json` pair per case. Every expected file is the
module's own return value, or its `SnapshotError` message as
`{"error": {"kind": "failed", "message": "..."}}`. The digests in
`content-hash*.expected.json` are therefore Python's, never digests recomputed
from the Rust output.

Inputs are synthetic: fake issue ids, `AM-nnn` identifiers, RFC-3339 timestamps
and 00000000-0000-4000-8000-0000000000nn project ids. No vault path, token or
real Multica id appears in a fixture. `snapshot_path` in the request is a bare
file name: Python is handed a temporary directory, and the generator replaces
the echoed temporary path with the requested name so the case stays portable.

## Cases reused from `test_backlog_promoter_snapshot.py`

| Python test | Cases here |
| --- | --- |
| `test_content_hash_is_stable_for_reordered_object_keys` | `content-hash`, `content-hash-reordered`, `load-snapshot-file` |
| `test_rejects_wrong_schema_version` | `validate-wrong-schema-version` |

Both are also ported as Rust tests in `tests/parity.rs`
(`content_hash_is_stable_for_reordered_object_keys`,
`rejects_wrong_schema_version`) so the assertions hold even when the fixture
directory changes.

## Skipped Python tests

Every remaining test in that file spawns a selector, the capture assembly or the
differential harness, which is outside a pure port. They are skipped, and the
skipped-test names are the two below plus the four selector/differential ones:

| Python test | Why it is skipped |
| --- | --- |
| `test_capture_assemble_write_is_hash_stable` | Calls `capture-backlog-promoter-snapshot.py`'s `assemble_snapshot`, which collects live Multica inventory. The write/load hash agreement it proves is covered here by `load-snapshot-file` and `write-canonical-snapshot`, plus `write_and_load_agree_on_the_identity_hash` in `tests/parity.rs`. |
| `test_python_rust_differential_matches_one_candidate` | Spawns `compare-backlog-promoter-selectors.py` and the Rust shadow selector; it compares selector output, not this helper contract. |
| `test_selector_snapshot_input_selects_without_multica` | Spawns `select-backlog-promotions.py`. |
| `test_pr_candidates_without_urls_are_serialized_within_project` | Spawns `select-backlog-promotions.py`. |
| `test_selector_snapshot_input_invalid_stops` | Spawns `select-backlog-promotions.py`. |
| `test_age_boost_proposals_emitted_without_apply_flag` | Spawns `select-backlog-promotions.py`. |

## Synthetic cases the Python tests imply but do not cover

- `validate-*`: wrong and missing schema version, wrong controller, a missing
  required field, blank `now_jst`, non-array `issues`, non-object `limits`, an
  `error` object rejected without `allow_error` and accepted with it, a
  malformed `error`, a truncated `limits` block rejected and accepted, a
  `bytes_truncated` block whose `truncation_reason` is null, a non-object issue
  entry, and an issue missing `id` or `status`.
- `apply-limits-*`: the issue cap, the byte cap and both caps at once with the
  recorded reason, zero limits falling back to the defaults, an empty and a
  missing `limits` block, non-object rows filtered out of both inventories, and
  both out-of-bounds messages.
- `content-hash-non-ascii`: a digest over literal UTF-8 Japanese text.
- `canonical-json-*`: sorted keys, literal non-ASCII, control-character
  escapes, and the simple float spellings the JSON wire format shares with
  Python.
- `issue-has-running-run-*`: the explicit flag winning over the counts, the
  `active_run_count`/`queued_run_count` fallback, and an absent key.
- `evidence-for-issue*`: a present row, a missing row and a non-object value.

`canonical_bytes_keep_python_spelling` and
`non_finite_numbers_fail_instead_of_serialising` in `tests/parity.rs` assert the
spelling and the non-finite boundary directly; the crate README lists the
remaining deliberate divergences.
