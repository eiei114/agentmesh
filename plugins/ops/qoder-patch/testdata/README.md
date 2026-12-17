# Qoder patch parity fixtures

The expected files are generated from the vault's `qoder-patch.py`. Each
`<name>.input.json` is a stdio request with an `op` field (`parse`, `latest`,
`usable_reasons` or `evaluate_latest`); the generator calls the matching Python
function directly and writes `<name>.expected.json`. `evaluate_latest` composes
`latest` and `usable_reasons` the way the module's `main` builds its report. It
never runs `multica`, `git` or the module's `main`, never runs the vault's
`mise` pin and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/qoder-patch/testdata/generate_expected.py
```

The generator imports `qoder-patch.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. It needs no vault
files: every input is a synthetic request.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: no real issue id, repository URL, agent name
or vault path appears in them. The module has no Python test file, so the cases
below come from the slice's coverage list.

## Coverage

- `parse-*`: text without a marker, an unclosed marker, a full success response
  with every field and a fenced `diff --git` patch, CRLF input, bold, backticked
  and indented field variants, a field value on the next line, blank-line and
  single-fence stripping (backtick, tilde, one-sided, doubled, info string, not
  a fence), empty and whitespace patches, a non-diff patch, `FILE_SHA256` with
  plain, `*` and backticked entries and its section boundaries,
  `branch`/`head_sha`/`pr_url` normalization (`none`, `N/A`, `-`, empty) and
  `pushed` true and false.
- `latest-*`: no comments, no patch comment, several comments out of order, an
  older patch followed by a newer non-patch comment, `body` versus `content`,
  equal and missing timestamps, and non-string ids and timestamps.
- `reasons-*`: every reason, the order of all four reasons together, and the
  boundaries of the `diff --git ` and 40-character hex checks.
- `evaluate-*`: the combined operation, usable and unusable.
