# Python parity fixtures

All fixtures are synthetic; no live issue data is used. Two kinds share this
directory:

- Inputs without an `op` key are one issue object. The expected document is the
  exact reason string or `null` returned by `blocked.py::protected_reason`.
  `null` means no protection matched, not authorization to take a recovery
  action.
- `fingerprint-*.input.json` are `{"op": "fingerprint", "issue", "dependencies",
  "runs", "prs"}` requests. The expected document is the 24-character string
  returned by `blocked.py::fingerprint(issue, dependencies, runs, prs)`. The one
  exception is `fingerprint-missing-id`: Python raises `KeyError` on
  `issue["id"]`, so its expected file is the port's `invalid_request` error
  document, which the generator produces by calling Python and translating the
  `KeyError` on `id`.
- `raw/*.input.json` / `raw/*.expected.json` are additional fingerprint cases
  whose wire input must be read without parsing numbers into
  `serde_json::Value`. They cover integers beyond `u64`, integer `-0`, and
  those values inside packed metadata. The generator writes these expected
  files from `blocked.py::fingerprint` too; `tests/parity.rs` and
  `tests/stdio.rs` compare the raw-text and binary paths, because
  `agentmesh_ops_kit::check_parity` compares parsed `Value` documents.

The generator calls the original functions; the exact command that produced
every `.expected.json` is the one below.

From the repository root, set `VAULT_ROOT` to the notes checkout and run:

```sh
python -B plugins/ops/blocked-protection/testdata/generate_expected.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-blocked-protection --test parity
```

The title-verb boundary uses a checked-in range table for Python's Unicode
`re` word characters, not Rust's `char::is_alphanumeric`. For example, the
combining marks U+05B0 and U+0345 are not Python word characters, but U+00B2
(superscript two) is. The table pins the local reference Python 3.14's Unicode
16.0.0 word classification. To regenerate it with that Unicode version:

```sh
python -B plugins/ops/blocked-protection/testdata/generate_word_ranges.py
```
