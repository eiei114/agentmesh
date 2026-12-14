# Log-aware feedback-to-session join parity fixtures

Expected files are generated from the vault's read-only
`log_aware_token_efficiency_common.py` implementation. From the AgentMesh
repository root in Git Bash, run:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts python plugins/ops/log-aware-feedback-session-join/testdata/generate_expected.py
```

That is the exact command used to generate the checked-in expected files. If
your vault checkout is elsewhere, substitute the directory containing
`log_aware_token_efficiency_common.py`:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="/path/to/your/vault/4_Project/Multica-Agent-Strategy/Scripts" python plugins/ops/log-aware-feedback-session-join/testdata/generate_expected.py
```

The generator reads every `*.input.json` here, calls the Python function the
request's `op` names, and rewrites the matching `*.expected.json`. It raises
instead of writing when a fixture does not show the behaviour its name claims,
so a case cannot quietly stop covering the rule it pins. Nothing is read from
disk beyond these fixture files and no path is created.

Every fixture carries only synthetic data: session files under a relative
`sessions/` directory, `DOT-` shaped issue keys, `https://github.com/example/...`
pull URLs and no host names or credentials. The session records have the shape
`extract_session_usage` produces, because the wrapper passes them in already
built.

The fixtures reuse the vault's `test_join_direct_session_and_orphans`,
`test_join_missing_session_file_warns`,
`test_join_fallback_context_without_session_file` and
`test_join_uses_issue_key_from_session_workdir`, and add:

- two events on the same issue key where the first takes the worked session and
  the second joins by `issue_key_context` (its key is spelled in another case,
  which is how the raw-key context check can itself be first for that key), plus
  a byte-identical repeat that stays unmatched because the context check asks
  whether this event is the first for that exact key string;
- a duplicate `same_scope_key` pair, where both events join through
  `same_scope_context`;
- a compacted record whose `0` token totals and empty `warnings` are dropped,
  together with the `controller`/`source` and `feedback_code` fallbacks;
- `top_n` truncation of `top_token_events` and `orphan_sessions` while
  `orphan_session_count` stays uncapped;
- an event whose `session_file` is missing but whose `run_id` matches (warning
  emitted, `run_id_context` join) and another whose missing `session_file` still
  joins by `issue_key_workdir`;
- a missing session file with no join key at all, which stays unmatched and
  still warns;
- a path match that only holds after normalization (mixed case and backslashes);
- `known_cost_usd` null for `unpriced` metering and for `unknown`/`partial` cost
  status, and its drop from the compacted record;
- `_event_join_keys` and `_unique_strings` de-duplication, trimming and key
  order, plus `_event_session_paths` for a normalized and for an absent path;
- empty inputs and a non-object session record, which Python rejects with
  `AttributeError`, so the expected file is the port's `invalid_request`.

The expected files were generated on Windows with Python 3.14.

The Rust library and stdio binary are pure: they perform no file, shell,
network, Multica or Git operations. The parity test reads these fixtures from
the crate's `testdata/` directory only.
