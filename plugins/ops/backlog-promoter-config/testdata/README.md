# Backlog promoter config parity fixtures

The expected files are generated from the vault's
`agentmesh_backlog_promoter_config.py`. Each `<name>.input.json` is a stdio
request with an `op` field (`load_config` or `default_config_path`); the
generator calls the Python function directly and writes `<name>.expected.json`.
It never runs a Multica command, never runs the vault's `mise` pin, reads no
vault file and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/backlog-promoter-config/testdata/generate_expected.py
```

The generator imports the module from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. It needs Python 3.11 or
later (`tomllib`).

The module reads a file and expands `~` from the environment, while the port
takes the TOML text and a `home` in the request. The generator therefore feeds
the module a stub that returns the request's text and swaps the module's `Path`
for a POSIX path class whose `expanduser` uses the request's `home`. The
expectations do not depend on the OS the generator runs on. `generate_expected.py`
documents the few outcomes mapped to the kit's `failed` and `invalid_request`
shapes.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: paths such as `/synthetic/agentmesh`, a
commit and digest made of repeated hex, and no real secret, vault path or
Multica ID.

## Coverage

| Prefix | What it pins |
| --- | --- |
| `load-` | minimal and full live-shaped configs, malformed TOML, empty and CRLF documents |
| `request-`, `default-path-` | request shape errors and `default_config_path` joins |
| `forbidden-` | every forbidden key (top level, nested, inside arrays, arrays of tables, mixed case, `token`/`secret`/`password` substrings), source-order first match, scan before schema |
| `schema-` | wrong, missing, empty and non-string `schema_version` with Python `repr` quoting |
| `authority-`, `shadow-enabled-` | default, valid, padded, invalid authority and the shadow flag |
| `pins-`, `tag-`, `commit-`, `target-`, `sha256-`, `check-order-` | pin validation and the order of the checks |
| `root-`, `pin-file-`, `app-manifest-`, `paths-`, `windows-style-` | `~` expansion, path normalisation, joins, absolute and `..` rejection |
| `canary-`, `shadow-` | project key validation, `max_normal_promotions_per_run` coercion and the 0..20 range edges, shadow defaults |
| `toml-` | dotted keys, inline tables, out-of-order tables, literal strings, source order |
