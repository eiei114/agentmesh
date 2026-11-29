# Offline Dependabot classification (Python parity)

From the AgentMesh repository root, use CPython 3.14 and set `VAULT_ROOT` to
the vault checkout root. This command generated all expected files from the
vault's `dependabot.py`, not from the Rust implementation:

```bash
python plugins/ops/dependabot/testdata/generate_expected.py "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts"
cargo test -p agentmesh-ops-dependabot
```

The generator calls only `version`, `manifest_updates`, and `lock_updates`;
the fixtures are synthetic and do not require GitHub or npm access.

The binary accepts one JSON request: `{"op":"version","value":"^1.2.3"}`
or `{"op":"manifest_updates","before":{...},"after":{...}}` (same
arguments for `lock_updates`). Source `ValueError` messages are returned as
kit `failed` errors. Malformed JSON and missing or unknown operations are
kit `invalid_request` errors. A non-object lock root is rejected with
`unsupported_npm_lock_schema`; Python's `lock_updates` assumes object roots.
Classification compares version components without a `u64` ceiling. The
standalone `version` JSON response rejects a component above `u64::MAX` with
`version_component_out_of_json_range`: the kit's `serde_json::Value` cannot
return such an integer exactly without changing workspace-wide JSON features.

For exact shadow comparisons, serialize dependency maps in `before` and
`before.packages` in lexical key order on the Python side (e.g. use a shared
`json.dumps(request, sort_keys=True)` input). The kit's JSON representation
orders keys lexically, while Python walks those maps in insertion order.
Otherwise an unsorted input can reorder the update array or select a different
first rejection when multiple entries are invalid. The fixtures put the
traversed Python `before` keys in the same order as the kit.

`integrity` is checked for SHA-512 digest encoding and length, not against
downloaded tarball bytes. This port never fetches or applies updates.
