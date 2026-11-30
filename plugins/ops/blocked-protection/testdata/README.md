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
