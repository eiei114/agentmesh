# Lane projection parity fixtures

From the AgentMesh repository root, with `VAULT_ROOT` set to the root of a
local notes checkout, run this command in Bash to regenerate every expected
file:

```bash
python -B -X utf8 plugins/ops/free-implementation-lanes/testdata/generate_expected.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
```

The generator imports the vault's `free_implementation_lanes.py` and calls its
original `dispatch_inventory` and `active_lanes`. Every upstream value the
Python code would otherwise load comes from the fixture: `policy` is written to
a temporary `free-implementation-lanes.json` and read back through the real
`load_policy`, `inventory` is written to a temporary state directory and read
back through the real `load_inventory`, and `exhausted_models` replaces the
`health.json` read by patching `active_exhausted`. `health.json` is never
created, and no live Multica, git, network or state write happens. The Rust
tests need only the checked-in pairs.

Each `<name>.input.json` is one stdio request:

| field | meaning |
| --- | --- |
| `policy` | parsed `Registry/free-implementation-lanes.json`, `null` when unreadable, or raw text |
| `inventory` | parsed state `implementation-lanes.json`, `null` when unreadable, or raw text |
| `exhausted_models` | `active_exhausted()`'s object keyed by model ID, or `null` when unreadable |

A raw string document covers the unparseable-file case the way a truncated or
corrupt JSON file would arrive. `exhausted_models` values are ignored, exactly
as Python's membership test ignores them.

Cases cover:

- unsorted active rows with an appended draining row, proving rank order and
  that only active rows are projected;
- exhausted active lanes, where the name list still carries every active lane
  and only the flag differs;
- an empty inventory and an inactive-only inventory, both still available with
  no lanes;
- a duplicate active rank, a duplicate model, and a name that does not derive
  from its model, which all disable the fleet;
- the policy template ID reused as a lane ID;
- a float `rank` and a float `top_n`, which are not Python `int`s;
- a model without a `-free` suffix, which keeps its whole short name;
- unavailable policy, inventory and exhaustion inputs, and an inventory that is
  not JSON.

The expected document is the stdio binary's stdout: `available`, the loaded
`policy` (or `null`), the ranked `lanes` with each row's `exhausted` flag, and
`active_lane_names`. Python returns `(None, [])` from `dispatch_inventory` for
every rejected or unavailable input, which is the `available: false` document.

The parity test also passes the raw inputs through the built stdio binary.
