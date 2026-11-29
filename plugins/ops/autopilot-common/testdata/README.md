# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout
root and run in Bash:

```bash
python plugins/ops/autopilot-common/testdata/regenerate.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/autopilot_common.py"
cargo test -p agentmesh-ops-autopilot-common --test parity
```

The generator executes the seven original helper definitions with the original
key limit, without importing or running any controller code. The inputs are
synthetic. They cover single-level wrapper precedence, packed values, fallback
and null handling, list coercion, raw key counts, and zero/negative headroom.
Packed JSON cases check that integer `-0` becomes `0`, while `-0.0` and
`-0e0` stay negative floating-point zero. Quoted text is unchanged by this
normalization.

The Rust decoder retains serde_json's recursion limit: each packed JSON
string can contain at most 127 levels of arrays/objects, counting its root
container. This is an intentional parity exception for deeper JSON that
Python can decode. Above the limit, a packed value stays a string, and a
packed metadata map that cannot be decoded returns the supplied lookup
default. The fixtures cover the largest accepted depth for both operations;
`over_depth_packed_json_preserves_fallbacks` tests the first rejected depth
through the library and stdio.
