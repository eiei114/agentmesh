# Python parity fixtures

Each input is one synthetic issue object. The expected document is the exact
reason string or `null` returned by `blocked.py::protected_reason`. `null`
means no protection matched, not authorization to take a recovery action.
The fixture generator calls the original classifier with no live issue data.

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
