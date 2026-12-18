# Vault evidence router

This crate ports the pure routing core of `vault_evidence_router.py`: it decides
whether an evidence-seeking vault query belongs to AgentMesh evidence
compilation or stays on qmd, builds the `agentmesh evidence compile` command,
and turns a compile attempt into a result or a named qmd fallback. Python
remains authoritative until a separate owner decision switches the controller.

Ported: `CONTRACT_PATH`, `GRAPH_PATH`, `DEFAULT_NAMESPACE`, `DECISION_MARKERS`,
`AGENT_RUN_MARKERS`, `REVIEWED_SCOPE_MARKERS`, `RouteDecision`,
`classify_query`, `build_compile_command` and the decision flow of
`route_query`.

Not ported, and kept in the vault wrapper: `default_vault_root`,
`resolve_agentmesh`, `mise_tools`, the temp query file and its cleanup, and the
subprocess call. The crate reads no environment variable, writes no file, runs
no process, reaches no network and never keeps query text.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Request fields | Result |
| --- | --- | --- |
| `classify` | `query` | `{route, kind, reason}` |
| `build_compile_command` | `executable`, `root`, `query_path`, `kind`, optional `namespace` | the argument list |
| `evaluate_route` | `query`, optional `force_kind`, `contract_exists`, `agentmesh_available`, `runner` | the `route_query` result object |

`runner` is `{"outcome": "completed", "returncode": <int>, "stdout": <string>}`,
`{"outcome": "timeout"}` or `{"outcome": "start_failed"}`. `contract_exists`,
`agentmesh_available` and `runner` are only required once the flow reaches the
step that needs them, in `route_query` order. A request that is not an object,
an unknown `op`, a missing or mistyped field, or a `query_path` outside `root`
returns `{"error": {"kind": "invalid_request", "message": ...}}`.

The wrapper calls `build_compile_command` itself to get the command it runs, and
`evaluate_route` with the outcome afterwards; the result is the same object
Python returns, field for field.

## Known differences

- `root` is echoed into `--root` unchanged: pass the wrapper's `str(root)` of the
  resolved root, as Python does. Only the relative query path is normalized.
- `casefold` is `char::to_lowercase` plus the full-fold expansions that can
  produce marker letters (`ß`, `ſ`, `µ`, `ς`, `ﬀ`..`ﬆ`). Other characters whose
  full case fold is not their lowercase cannot form any marker.
- Packet parsing uses `serde_json`: Python's `NaN`/`Infinity` literals are
  invalid JSON here (`agentmesh_invalid_json`).

Parity fixtures are in `testdata/`; see `testdata/README.md`.
