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
The stdio adapter uses kit errors and exit codes. It retains member order in
the `before` dependency and package maps, compares integer tokens without
rounding, and emits `version` components as exact JSON integers, without
changing shared JSON map or number behavior. Float tokens use binary64 as in
Python; mixed comparisons check the exact integer represented by the float.

The top-level fixtures run through kit `check_parity` and the binary. The
fixtures under `wire/` exercise input order and exact integer input/output, which
cannot be checked by kit's parsed `Value` interface. The binary test feeds
the original fixture bytes and checks successful `version` integer tokens
directly against the Python output to catch any loss of precision.

`integrity` is checked for SHA-512 digest encoding and length, not against
downloaded tarball bytes. This port never fetches or applies updates.
