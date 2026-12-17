# Backlog promoter config

This crate ports `agentmesh_backlog_promoter_config.py`: the secret-free loader
for the AgentMesh Backlog Promoter runtime config. It rejects credential, path
and shell keys and validates the release pin before a controller uses the
config. Python remains authoritative until a separate owner decision switches
the controller.

Ported: `SCHEMA_VERSION`, `ALLOWED_AUTHORITY`, `FORBIDDEN_KEYS`, the two
hex patterns, `_scan_forbidden`, `load_config` (with every default, coercion and
`ConfigError` message) and `default_config_path`.

The crate is pure: no file, shell, network, Multica or Git access and no state
file. The vault wrapper reads the config file, passes its text and compares the
result with Python in shadow.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `load_config` | `toml_text` (string), optional `home` (string) | `{"ok": true, "config": {...}}` or `{"ok": false, "error": {"type": "ConfigError", "message": ...}}` |
| `default_config_path` | `vault_root` (string) | `{"path": ...}` |

A request that is not an object, a missing or unknown `op`, or a field of the
wrong type returns `{"error": {"kind": "invalid_request", ...}}`. TOML text
that does not parse, or a value Python would reject with a non-`ConfigError`
exception (a truthy non-table `shadow` or `canary`, a `max_normal_promotions_per_run`
that `int()` cannot convert), returns `{"error": {"kind": "failed", ...}}` with a
fixed message.

`config` carries every field of `AgentMeshBacklogPromoterConfig` under the same
names, plus `dual_run_enabled`. Paths are POSIX strings: `agentmesh_root` (with
`~` expanded from `home`), `app_manifest` and `pin_file` joined to it.
`home` is needed only when `paths.agentmesh_root` starts with `~`; without it the
request fails.

## Behaviour kept from Python

- The forbidden-key scan runs first, over the whole document in source order, so
  the first offending key wins and a forbidden key hides a wrong schema.
  Matching is on the lowercased key: the exact names, or any key containing
  `token`, `secret` or `password`. Array items are reported as `name[index]`.
- Values are coerced the way Python does: `str(x or default)`, so `0`, `false`,
  `""`, `[]` and `{}` fall back to the default and any other value is
  stringified. `max_normal_promotions_per_run = 0` therefore means 1, while the
  string `"0"` is 0.
- `paths.agentmesh_root` is never reported as missing: an empty path renders as
  `.`, so `str(Path(...))` is never empty.
- `shadow` and `canary` are not type-checked; a truthy non-table fails only when
  its first field is read, after the earlier checks.

## Differences recorded

- Paths follow `PurePosixPath`. On Windows, Python's `Path` treats `\` as a
  separator and `/x` as not absolute; the parity fixtures pin the POSIX result.
- `~user` is not expanded; only `~` and `~/...` use `home`.
- Python's `tomllib` implements TOML 1.0 and the `toml` crate TOML 1.1, so a
  document using 1.1-only syntax parses here and fails in Python.
- `repr()` of a non-string `schema_version` and `str()` of arrays, tables and
  datetimes follow Python for the common cases; exotic floats, `repr` of a
  datetime inside a container and the Unicode printable table for `repr(str)`
  are approximated. Only `schema_version` is echoed with `repr`.
- `int()` accepts ASCII digits only and saturates beyond `i128`.
