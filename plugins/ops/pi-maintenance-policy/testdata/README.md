# Pi maintenance policy parity fixtures

The expected files are generated from the vault's `pi_maintenance.py`. Each
`<name>.input.json` is a stdio request with an `op` field (`load_policy`,
`in_scope`, `new_work_allowed` or `weekly_dependabot`); the generator calls the
matching Python function directly and writes `<name>.expected.json`. For
`load_policy` it writes the request's `text` into a temporary directory at the
module's `POLICY_PATH` and calls `load(root)`, so the file read stays Python's.
It never runs a Multica command and never reads or writes the real policy file.

From the repository root:

```sh
python plugins/ops/pi-maintenance-policy/testdata/generate_expected.py
```

The generator imports `pi_maintenance.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere.

The inputs are hand-authored synthetic requests and are committed; only the
expected files are regenerated. The only project key text is the public `pi-`
prefix.

## Cases

- `load-*`: the live policy shape, empty text (a missing file reads as parse
  error), malformed JSON, an array root, `schema_version` `2`, `"1"`, `1.0`,
  `true`, `null` and absent, a missing and an empty `project_key_prefix`, and
  extra keys that must come back unchanged.
- `in_scope-*`, `new_work_allowed-*`, `weekly_dependabot-*`: keys on and off the
  prefix, a key equal to the prefix, an empty and a `null` key, an empty policy
  and an empty prefix.
- `new_work_allowed-new-work-*`: `new_work` as `false`, `true`, `0`, `null`,
  `"false"` and absent, each on and off the prefix.
- `weekly_dependabot-lane-*`: `enabled` as `true`, `"true"`, `1`, `null`,
  `false` and missing, plus a list, `true` and a string in place of the object,
  and an absent lane, each on and off the prefix.

## Finding: `schema_version` 1.0 is accepted by Python

The seed expected JSON `1.0` to be rejected. Python's `raw.get("schema_version")
!= 1` is false for `1.0` and for `true`, so `load` accepts both and returns the
document unchanged. The fixtures `load-schema-version-float-one` and
`load-schema-version-true` pin that Python behaviour, and the crate matches it;
a stricter reading would make the shadow comparison fail on those inputs.
