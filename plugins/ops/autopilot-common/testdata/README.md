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
