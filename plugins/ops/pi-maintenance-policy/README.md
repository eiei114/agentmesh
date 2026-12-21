# Pi maintenance policy

This crate ports `pi_maintenance.py`: the maintenance-only policy for the `pi-*`
projects. Python remains authoritative until a separate owner decision switches
the controller.

Ported: `POLICY_PATH` (documentation only), `load`, `in_scope`,
`new_work_allowed` and `weekly_dependabot`. Reading the policy file, shadow
wiring and every caller stay in the vault.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `load_policy` | `text` (the policy file text) | the policy object unchanged, or `{}` |
| `in_scope` | `key`, `policy` (object) | bare JSON boolean |
| `new_work_allowed` | `key`, `policy` (object) | bare JSON boolean |
| `weekly_dependabot` | `key`, `policy` (object) | bare JSON boolean |

A request that is not an object, an unknown `op`, a missing or mistyped field
returns `{"error": {"kind": "invalid_request", "message": ...}}`. `key` may be
`null`, which reads as the empty string.

## Decisions

- `load_policy` returns `{}` for a parse error, a non-object, a
  `schema_version` that is not equal to `1`, or a falsy or absent
  `project_key_prefix`; otherwise the document is returned unchanged. Python's
  `!= 1` accepts `1`, `1.0` and `true`; so does this crate.
- `in_scope`: the prefix is non-empty and the key starts with it.
- `new_work_allowed`: only the JSON boolean `false` in scope disables new work;
  `0`, `null`, `"false"` and a missing key leave it allowed.
- `weekly_dependabot`: only `enabled: true` inside an object turns the lane on;
  `1`, `"true"` and `null` do not.

A non-string prefix or key is stringified with Python's `str()` for integers
and booleans; floats and containers are best effort.

The library and binary are pure: no file, shell, network, Multica or Git access.
