# Docs/implementation contract parity fixtures

The expected files are generated from the vault's
`docs_implementation_contract_lint.py`. Each `<name>.input.json` is a stdio
request with an `op` field (`normalize_contract`, `load_contract`,
`lint_docs_implementation_contract`, `assert_docs_implementation_contract` or
`main`); the generator calls the matching Python function directly and writes
`<name>.expected.json`. The `main` cases run the real `main()` over files in a
scratch directory, so their payload and exit code are the CLI's own; the exit
codes are written to `exit-codes.json` (a case that is not listed exits 0).
Nothing runs a Multica command or the vault's `mise` pin, and the generator
writes only the expectation files.

From the repository root:

```sh
python plugins/ops/docs-implementation-contract/testdata/generate_expected.py
```

The generator imports `docs_implementation_contract_lint.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. It needs no vault files:
every input is a synthetic request.

The input files are hand-authored and committed; only the expected files and
`exit-codes.json` are regenerated. Inputs are synthetic — no vault path,
Multica ID or agent name appears in them.

## Reused vault cases

| Vault test or constant | Fixtures |
| --- | --- |
| `IMPLEMENTED_CONTRACT` | `normalize-implemented-fixture` |
| `test_valid_fixture_satisfies_docs_implementation_contract` | `lint-valid-fixture`, `assert-valid-fixture` |
| `test_invalid_fixture_reports_doc_and_implementation_drift` | `lint-invalid-fixture`, `assert-invalid-fixture` |
| `test_markdown_contract_block_loads_json` | `load-markdown-one-fence`, `load-json-text` |
| `test_cli_accepts_valid_fixture` | `main-valid-fixture` (exit 0) |
| `test_cli_rejects_invalid_fixture` | `main-invalid-fixture` (exit 1) |

## Additional fixtures

Beyond the vault tests, by prefix:

- `normalize-*`: unknown top-level and command keys (including keys that need
  quotes in a Python `repr`), a wrong, non-string, null and missing
  `schema_version`, a non-object root, `commands` as a list of command strings,
  as a falsy scalar and as an invalid scalar, a command spec given as a bare
  option list, `null`, a scalar and an object, `counts` that is not an object,
  a `bool`, non-integer and string count, blank string and non-string
  elements, a single string field, `strip()` of Unicode whitespace, the `name`
  stringification, the order in which the checks fire and idempotence over the
  function's own output.
- `load-*`: JSON text, padded and BOM-prefixed text, one fence (with and
  without a label), a fence with trailing spaces or blank lines after the
  marker, zero and two fences, an unterminated fence, a fence whose body is not
  an object and a fence with an invalid contract.
- `lint-*`: one fixture per violation kind in both directions, the top-level
  and command-level `precondition` subjects, all fifteen codes in one case,
  violation ordering, integer, negative and large counts, un-normalized inputs
  and the documented-first format error.
- `assert-*`: the eight-violation cap in the summary and a format failure.
- `main-*`: Markdown and JSON text on either side, zero and two fences, a
  refused `bool` count, a wrong and a missing `schema_version`, the default
  labels and the order of the two format failures.
