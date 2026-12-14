# Log-aware session usage parity fixtures

Expected files are generated from the vault's read-only
`log_aware_token_efficiency_common.py` implementation. From the AgentMesh
repository root in Git Bash, run:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts python plugins/ops/log-aware-session-usage/testdata/generate_expected.py
```

That is the exact command used to generate the checked-in expected files. If
your vault checkout is elsewhere, substitute the directory containing
`log_aware_token_efficiency_common.py`:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="/path/to/your/vault/4_Project/Multica-Agent-Strategy/Scripts" python plugins/ops/log-aware-session-usage/testdata/generate_expected.py
```

The generator reads every `*.input.json` here and rewrites the matching
`*.expected.json` from the Python functions. Python needs a session file for
`extract_session_usage`, `session_id_from_path`, `parse_session_timestamp` and
`_session_in_window`, so the generator passes a stand-in object that answers
`exists()`, `stat()`, `read_text()` and `stem` from the request fields. Nothing
is read from disk and no path is created.

An `extract_session_usage` request carries the facts the vault wrapper would
have taken from the file: `session_file` (echoed as `session_file` and used for
`session_id`), `exists` (default true), `size_bytes`, the JSONL `text` or its
already-split `lines`, and `stat_error` / `read_error` when the stat or the read
failed. The generator refuses a fixture whose `size_bytes` is not the UTF-8
length of the text, or whose `lines` are not what `text.splitlines()` returns
for the joined text.

The fixtures use only synthetic sessions (no real session ids, no home or vault
paths, no credentials, Multica-shaped issue ids only). They cover the three
vault tests this slice reuses
(`test_extract_session_usage_normal_and_malformed`,
`test_extract_session_usage_missing_usage`,
`test_extract_session_metadata_from_issue_workdir`) plus:

- a missing session file, a failed stat, a failed read, unparseable lines,
  non-object JSON lines, and missing usage together with a malformed line (so
  only `malformed_lines=1` warns);
- provider and model falling back to `unknown`, and the message-first
  `model_change` carry-over;
- `usage_by_model` ordering by cost then tokens, both descending, with
  first-seen order kept for a tie, and six-decimal rounding of the totals;
- tool-loop indicators in pattern order without duplicates;
- a file name that carries no parseable timestamp, an invalid month, an invalid
  day, and a wrong separator;
- `_session_in_window` accepting and rejecting at both bounds, the file-name
  timestamp winning over the mtime, the mtime fallback, and a stat failure;
- `known_cost_usd` for numbers, integer costs, text costs, a non-numeric text,
  a boolean, a negative value, a token-bearing zero with and without pricing,
  `unpriced` metering and a `partial` cost status;
- `summarize_costs` for no rows, all-unknown rows, nested partial subtotals and
  six-decimal rounding;
- `format_cost_usd` for an integer, a whole float, a large float, text and a
  missing value.

`issue_workdir_pattern` and `tool_loop_patterns` pin the module constants.
`issue_key_from_workdir` fixtures use `C:` roots and forward slashes only, so
the expected value does not depend on the host OS. The expected files were
generated on Windows with Python 3.14.

The Rust library and stdio binary are pure: they perform no file, shell,
network, Multica or Git operations. The parity test reads these fixtures from
the crate's `testdata/` directory only.
