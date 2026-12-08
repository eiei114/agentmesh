# Completion bundle integrity checks

This crate ports `journal_digest` and the decoded-value seal, schema and
journal checks in `load_bundle` from the vault's
`review-completion-native.py`, plus the `digest_json` they depend on from
`review-completion-common.py`.

A completion receipt travels as a content-addressed bundle:
`store_bundle` writes `{"schema_version": 1, "payload": …, "payload_sha256":
<seal>}` under the seal it computes, and every reader re-derives both digests
before trusting the receipt. This port keeps that check and nothing else:

- `digest_json` — lowercase SHA-256 hex of Python's
  `json.dumps(value, sort_keys=True, separators=(",", ":"),
  ensure_ascii=False)`, byte for byte.
- `journal_digest` — `digest_json` of a receipt without its own
  `journal_sha256`, so the seal never hashes itself.
- `load_bundle` — the seal format, `schema_version`, `payload_sha256` and the
  receipt's journal digest, in Python's order, returning the payload with
  `bundle_id` stamped on.

## What stays outside the port

The caller reads the bundle file and passes the decoded document. Python's
path checks — no symlink, the resolved parent is the store, at most 4 MiB — are
filesystem checks and stay in the vault wrapper. Nothing here probes Multica,
admits a receipt, writes back, opens a file or uses the network, and no
delivery authority follows from a passing bundle. Python remains the authority.

## stdio

One JSON request on stdin, one JSON result on stdout.

```json
{
  "seal": "<64 lowercase hex characters>",
  "bundle": {
    "schema_version": 1,
    "payload": { "receipt": { "schema_version": 1, "journal_sha256": "<digest>" } },
    "payload_sha256": "<same seal>"
  }
}
```

A valid bundle exits 0 with the payload plus `bundle_id`:

```json
{
  "receipt": { "schema_version": 1, "journal_sha256": "<digest>" },
  "bundle_id": "<the seal>"
}
```

A rejected bundle is a handled failure: exit 1, stdout
`{"error": {"kind": "failed", "message": "<reason>"}}`, and the reason on
stderr. The reasons are Python's: `completion_bundle_id_invalid` (seal),
`completion_bundle_digest_invalid` (schema or payload digest) and
`completion_journal_digest_invalid` (journal). A request that is not a JSON
object, or that omits `seal` or `bundle`, exits 2 as `invalid_request`.

```bash
cargo run -q -p agentmesh-ops-review-completion-native \
  < plugins/ops/review-completion-native/testdata/valid-bundle-null-optional-evidence.input.json
```

## Deliberate differences

- **Integer magnitude.** Python integers are unbounded, so `json.dumps` writes
  every digit of e.g. `18446744073709551617`. `serde_json` parses a number
  larger than `u64` as an `f64`, and the digest then spells it in Python's
  float form. Bundles carry run ids, digests and counts; the fixtures stay
  inside `i64`/`u64` and no fixture depends on the difference.
- **A bundle that is not an object.** Python reaches `bundle.get` and raises
  `AttributeError`; the port answers `invalid_request`, because the document
  shape is the harness's, not the bundle's. A `payload` or `receipt` of the
  wrong type is Python's own `completion_bundle_digest_invalid` /
  `completion_journal_digest_invalid` and is covered by a fixture.
- **`schema_version` equality.** Python writes `schema_version != 1`, where
  `1.0 == 1` and `True == 1`; the port keeps that numeric equality and proves
  it against Python. An unsupported schema is rejected regardless.

Python's `json.dumps` accepts `NaN`/`Infinity`; JSON cannot carry them, so a
parsed request never reaches that spelling and the crate has nothing to answer.
