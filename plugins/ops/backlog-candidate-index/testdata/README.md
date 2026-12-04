# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash:

```bash
python plugins/ops/backlog-candidate-index/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/backlog_candidate_index.py"
cargo test -p agentmesh-ops-backlog-candidate-index --test parity
```

The generator imports only `backlog_candidate_index.py` (by path, with
`importlib`, so no selector, apply script, controller or Multica call runs) and
writes one `.input.json`/`.expected.json` pair per case. Every expected file is
the module's own return value, never a value written by hand.

The crate has no filesystem access, so the generator is the only place Python
still sees one:

- `save_candidate_index` writes into a temporary directory and the generator
  reads the file back, which is how `payload` becomes "the document the caller
  would write".
- `update_candidate_index_after_apply` is handed the same temporary file.
  `payload` is the repaired document when the call changed something and `null`
  when it did not.
- `load_candidate_index` is handed the request's cache text as a file.

The request's `cache_exists` is Python's `path.exists()`: when it is false the
generator never creates the file, so the module's own guard produces the
expected answer.

`index-contract` is the only case that is not a function call: it reports the
module's `INDEX_STATUSES`, `ISSUE_FIELDS` and `DEFAULT_INDEX_TTL_MINUTES`.
`INDEX_STATUSES` is a `frozenset` there, so the generator sorts it for a stable
expected file.

Inputs are synthetic: `iss-am-nnn` ids, `AM-nnn` identifiers, RFC-3339
timestamps and `00000000-0000-4000-8000-0000000000nn` project ids. No real issue
id, captured Multica payload or vault path appears in a fixture.

## Cases reused from `test_backlog_candidate_index.py`

Every test in that file is reused; the mapping is below, and `tests/parity.rs`
also ported the four tests as Rust assertions so they hold even if the fixture
directory changes.

| Python test | Cases here |
| --- | --- |
| `test_refresh_requires_complete_backlog_and_blocked_scan` | `refresh-complete`, `refresh-early-stop`, `refresh-missing-status`, `refresh-empty-reason-is-complete`, `refresh-no-statuses` |
| `test_candidate_states_are_deterministic` | `state-age-boosted`, `state-split-required`, `state-blocked-status`, `state-ready`, plus the precedence cases below |
| `test_cache_round_trip_stale_and_sanitized_fields` | `save-cache-round-trip`, `save-empty-issues`, `load-cache-hit`, `load-cache-stale`, `load-cache-hit-at-exact-ttl` |
| `test_apply_update_removes_promoted_and_marks_age_boosted` | `update-removes-promoted-and-marks-age-boosted`, `update-nothing-to-do`, `update-promoted-wins-over-age-boosted` |

No Python test is skipped: none of them spawns a selector or calls Multica, so
the whole file is reachable from a pure port.

## Synthetic cases the Python tests imply but do not cover

- The precedence the classifier branches on: `state-human-owned`,
  `state-human-owned-beats-split-required`,
  `state-split-required-beats-blocked-metadata`,
  `state-blocked-metadata-waiting-on`, `state-blocked-metadata-reason`,
  `state-blocked-metadata-falsy-ignored`, `state-blocked-text-marker`,
  `state-blocked-text-marker-waiting-on`, `state-text-marker-not-at-line-start`
  and `state-truthy-non-boolean-flags`.
- A `metadata` value that is not an object: `state-metadata-not-an-object`,
  `state-metadata-missing`, `save-age-boosted-and-metadata-not-object`,
  `update-metadata-not-an-object`.
- A full-width `：` blocked marker: `state-full-width-colon-blocked`.
- An `age_boosted: true` issue whose status is also `blocked`:
  `state-age-boosted-and-blocked`, and the same collision reached through the
  text marker in `state-age-boosted-with-text-marker`.
- A cache whose `generated_at` is in the future: `load-future-generated-at`
  (age clamps to `0`, status `hit`).
- An update pass over a cache the flag says is missing: `update-missing-cache`
  (must report unchanged, even though the request carries cache text).
- Every load status and gate: `load-miss`, `load-invalid-empty-file`,
  `load-invalid-json-text`, `load-invalid-schema-version`,
  `load-invalid-missing-schema-version`, `load-invalid-generated-at`,
  `load-invalid-naive-generated-at`, `load-invalid-issues-truthy-number`,
  `load-schema-version-float`, `load-schema-version-true`.
- The `state_counts` the load hands back: `load-state-counts-preserved`,
  `load-state-counts-missing`, `load-state-counts-pairs`.
- The TTL edges: `load-stale-keeps-age-and-counts`, `load-zero-ttl`,
  `load-negative-ttl-clamps`, `load-cache-hit-at-exact-ttl`.
- `compact_issue`'s field selection: `compact-drops-nulls-and-extra-fields`,
  `compact-keeps-falsy-values-and-field-order`.
- The save filters and the payload spelling: `save-keeps-only-index-statuses`,
  `save-preserves-offset-in-generated-at`, `save-naive-now`.
- The repair pass's other shapes: `update-unknown-bucket` (the `unknown`
  bucket), `update-preserves-existing-metadata`,
  `update-invalid-cache-text`, `update-issues-truthy-number`,
  `update-drops-non-object-rows`, `update-falsy-id-is-empty-string`.

`every_state_bucket_appears` in `tests/parity.rs` asserts that the fixtures
between them produce all six buckets, so a new state cannot be added without a
case.
