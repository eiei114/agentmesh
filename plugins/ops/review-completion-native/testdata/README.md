# Completion bundle parity fixtures

Each `*.input.json` is one stdio request — the seal and an already-decoded
`<seal>.json` bundle — and each `*.expected.json` is Python's answer for it:
`load_bundle`'s return value, or its `ValueError` as
`{"error": {"kind": "failed", "message": "<reason>"}}`.

Every seal and every journal digest in these files was produced by the Python
implementation (`review-completion-common.digest_json` and `journal_digest`),
never recomputed from the Rust output, so a canonicalisation change fails here
instead of verifying a bundle Python would reject. `load_bundle` always opens
a file, so the generator writes each case into a throwaway store under its own
seal, calls the real function, and deletes the store; no path from it reaches a
fixture.

From the repository root, set `VAULT_ROOT` to the notes checkout and run:

```sh
python -B plugins/ops/review-completion-native/testdata/generate_expected.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-review-completion-native --test parity
```

The generator imports `review-completion-native.py` by path (its own
`importlib` load of `review-completion-common.py` comes with it). It runs no
controller, Multica CLI, git command or Autopilot, and reads no receipt store.
Bundle content is synthetic: `SYN-` issue, project and run ids, a
`synthetic-owner/synthetic-repo` PR URL, `synthetic:` evidence refs, and no
credential, artifact or vault path.

## Cases

| Case | Proves |
| --- | --- |
| `valid-bundle-null-optional-evidence` | `sdk_report` and `checkout_evidence` may both be `null` and are returned as given. |
| `valid-bundle-non-ascii-reordered-keys` | The seal reproduces with keys written out of order and literal non-ASCII text (`café`, `雪`, `😀`); a non-BMP key is compared by code point. |
| `valid-bundle-float-spellings` | Floats hash as Python spells them: `0.0`, `-0.0`, `0.0001`, `1e-05`, `1e-07`, `1000000000000000.0`, `1e+16`, `1e+20`, `0.30000000000000004`, `5e-324`, `1.7976931348623157e+308`. |
| `valid-bundle-string-escapes` | Strings hash as Python escapes them: `\b \t \n \f \r` short forms, lowercase `\u00XX` for the other control characters, and literal `"`, `\`, DEL, U+2028 and non-ASCII. |
| `valid-schema-version-float` | `schema_version: 1.0` passes, because Python compares `!= 1` numerically. |
| `valid-schema-version-true` | `schema_version: true` passes, because `True == 1` in Python. |
| `seal-mismatch` | A well-formed seal over a changed receipt is `completion_bundle_digest_invalid`. |
| `payload-sha256-mismatch` | A `payload_sha256` that disagrees with the seal is `completion_bundle_digest_invalid`. |
| `unsupported-schema` | `schema_version: 2` is `completion_bundle_digest_invalid`. |
| `payload-not-object` | A non-object payload is `completion_bundle_digest_invalid`. |
| `journal-mismatch` | A valid outer seal with a wrong receipt journal is `completion_journal_digest_invalid`. |
| `receipt-not-object` | A non-object receipt is `completion_journal_digest_invalid`. |
| `journal-sha256-absent` | A receipt without `journal_sha256` is `completion_journal_digest_invalid`. |
| `seal-uppercase`, `seal-short`, `seal-traversal`, `seal-not-string`, `seal-null` | The seal must be a lowercase 64-character hex digest: `A…`, 63 characters, `../foreign`, a number and `null` are all `completion_bundle_id_invalid`. |
| `seal-invalid-before-schema` | Error precedence: an invalid seal wins over an unsupported schema. |
| `digest-invalid-before-journal` | Error precedence: a payload digest mismatch wins over a wrong journal. |

## Not covered by a fixture

- A bundle that is not an object, and a request missing `seal` or `bundle`:
  Python raises `AttributeError` or never gets that far, so there is no Python
  output to record. The wire answer (`invalid_request`, exit 2) is asserted in
  `tests/parity.rs` and in the crate's unit tests.
- The path checks `load_bundle` performs before decoding — symlink, resolved
  parent, 4 MiB file size — belong to the caller that reads the file; this port
  receives the decoded document.
- Numbers outside `i64`/`u64`: `serde_json` cannot keep every digit, so the
  digest would differ from Python's integer spelling. No bundle carries one;
  the crate README records the boundary.
