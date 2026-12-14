# Local-issue import parity fixtures

Expected JSON is generated from the authoritative vault Python implementation
and only synthetic documents. From this crate directory, regenerate with:

```powershell
python .\testdata\generate_expected.py "C:\Users\Keisu\Projects\Notes\obsidian-note\4_Project\Multica-Agent-Strategy\Scripts\import-local-issues.py"
```

The generator loads that module (and the `task_spec_hash` helper it imports) and
calls the Python function named by each request's `op`. Nothing else is read
from the vault: every document, frontmatter line list, marker dict, issue
payload and dependency mapping is already in the request, exactly as the Rust
port receives it. `issue_metadata` receives `task_spec_hash` as an input field,
so the generator fails rather than write a fixture where the request value and
the Python-computed value disagree.

## Request shapes

| `op` | fields |
| --- | --- |
| `parse_scalar` | `raw` |
| `parse_frontmatter` | `text` |
| `serialize_frontmatter` | `lines`, `markers` |
| `normalized_source_for_hash` | `lines`, `body` |
| `validate_issue` | `issue`, `project` |
| `dependency_aliases` | `ref` |
| `slug_for_issue` | `path` |
| `resolve_ref` | `mapping`, `ref` |
| `multica_status_for_issue` | `issue`, optional `existing_status` |
| `partial_import` | `existing_issue`, `issue`, `metadata` |
| `issue_metadata` | `issue`, `blocked_by_issue_ids`, `blocked_by_issue_keys`, `task_spec_hash` |
| `metadata_value` | `value` |

`issue` is the `LocalIssue` projection: `path`, `rel_path`, `frontmatter`,
`body`, `normalized_source`, `source_hash`. `project` is a `ManagedProject`;
only its `key` is read.

## Corpus

The cases reuse `Scripts/test_import_local_issues.py` where it covers the same
helper: its `source()` frontmatter (`title`/`project_key`/`issue_type`/... plus
`ready_for_multica`, `status`, `multica_issue`, `multica_issue_id`) and its
`BODY` section skeleton, and its `partial_import` and marker-write cases. All
frontmatter, paths and identifiers are synthetic.

- `parse-scalar-*` cover each `parse_scalar` branch: the empty list, both
  booleans (including ASCII case folding and surrounding whitespace), a negative
  and a zero-padded integer, double- and single-quoted strings, a lone quote, an
  unquoted value with surrounding spaces, a float that stays a string, and a
  lone dash.
- `parse-frontmatter-*` cover valid scalar and block-list frontmatter (with a
  blank line, a comment and a no-colon line), CRLF input, a missing opener, an
  unterminated block, an empty block list, colons inside a value, a closing
  `---` that appears inside the body, a body that starts with a blank line, a
  lone-CR line break and a `U+2028` line break.
- `serialize-frontmatter-*` cover marker removal and the fixed
  `multica_issue`, `multica_issue_id`, `imported_at`, `import_status`,
  `source_hash` order, an empty marker dict, and a document whose frontmatter is
  only markers.
- `normalized-source-*` cover marker stripping with per-line `rstrip` and body
  `lstrip("\n")`, an unmarked document, and empty frontmatter lines.
- `validate-issue-*` cover a clean issue, a `project_key` mismatch, both early
  returns (`ready_for_multica`, `status`), the `issue_type` message, missing
  `REQUIRED_FRONTMATTER` keys in list order, missing `REQUIRED_SECTIONS` in list
  order, both `version_bump_required`/`version_bump_type` pairings, an invalid
  `pr_mode`, `stacked` with a wrong `stack_tool` and with the default, the
  `HITL`/`work_owner` rule, and null `status`/`version_bump_type` values.
- `dependency-aliases-*` cover a vault-relative path, a backslash path, a
  filename stem, a ref whose aliases dedupe (order preserved), a blank ref, a
  ref with no extension and a dotfile.
- `slug-issue-*` cover a nested path, a multi-dot name, a directory path, a
  trailing dot and a dotfile.
- `resolve-ref-*` cover an alias hit, a miss and a stored JSON null.
- `status-*` cover an existing status winning, an explicit null existing status,
  a `blocked` frontmatter status and a `ready` one.
- `partial-import-*` cover an unmarked file, an empty `multica_issue`, a marked
  file missing importer keys, a marked file at the 50-key limit, a marked file
  with every key present, and a non-object `metadata`.
- `issue-metadata-*` cover a full projection (stacked `pr_mode` gaining
  `stack_tool: gh-stack`, `source_roadmap`, dependency markers), a minimal
  projection whose nulls are dropped and whose missing specification hash
  becomes the string `null`, and a stacked projection that keeps an explicit
  `stack_tool`.
- `metadata-value-*` cover a boolean, an integer, a list, an object, a string
  and null.

## Known limits

The port reproduces Python's `str` whitespace, line splitting and `Path.stem`
semantics. Four corners of the runtime have no exact equivalent without a
Unicode table or arbitrary-precision numbers, and none is reachable from a real
local-issue frontmatter; they are listed in the crate docs. The corpus therefore
does not pin them:

- non-ASCII decimal digits in `parse_scalar` (`\d` in Python, ASCII only here);
- full Unicode case folding of `true`/`false`;
- an integer wider than `u64`;
- Python's `json.dumps`/`repr` spelling of a float exponent, and object key
  order inside a `metadata_value` string (`serde_json`'s map sorts keys, Python
  keeps insertion order), so object fixtures use already-sorted keys.

`Path.stem` differs between CPython versions for a name whose only dot is the
last character (`x.` keeps `x.` on the vault's macOS 3.9 runtime and becomes `x`
on 3.14). The corpus was generated on CPython 3.14 and `slug-issue-trailing-dot`
pins that spelling; real issue filenames and dependency references carry no
trailing dot.
