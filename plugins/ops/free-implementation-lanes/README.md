# Free implementation lane inventory projection

This crate ports the read-only part of the vault's
`free_implementation_lanes.py`: `dispatch_inventory` and `active_lanes`. It
does not create, drain, move or archive agents, does not touch the lifecycle
plan or its state writes, and does not read `health.json`. Python remains
authoritative.

The stdio binary reads one JSON document from stdin and writes one JSON result:

```json
{
  "policy": {"schema_version": 1, "template_id": "t", "top_n": 8, "per_lane_cap": 2, "global_free_cap": 6, "name_prefix": "OpenCode Free Runner "},
  "inventory": {"schema_version": 1, "ranking_at": "...", "lanes": []},
  "exhausted_models": {}
}
```

| Input | Meaning |
| --- | --- |
| `policy` | parsed `Registry/free-implementation-lanes.json`; `null` when unreadable |
| `inventory` | parsed state `implementation-lanes.json`; `null` when unreadable |
| `exhausted_models` | the already-computed exhausted set, keyed by model ID, or an array of IDs; `null` when unreadable |

The result is `available`, the loaded `policy` (or `null`), the ranked
`lanes` (each active row with its appended `exhausted` flag) and
`active_lane_names`.

The 24-hour exhaustion window belongs to the caller: `free_model_slot.active_exhausted`
applies it while building that set, so the port never samples a clock. A
`null` input reproduces Python's fail-closed branch: `dispatch_inventory`
returns `(None, [])` and only the free fleet is disabled. `active_lane_names`
still lists every active lane, an exhausted one included; the per-row flag is
what distinguishes them. A duplicate active rank, a duplicate model or name,
and a name that does not derive from its model reject the whole inventory rather
than picking one row.

Parity fixtures and the exact regeneration command are in
`testdata/README.md`.
