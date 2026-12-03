# Log-aware agent attribution parity fixtures

Expected files are generated from the vault's read-only
`log_aware_token_efficiency_common.py` implementation. From the AgentMesh
repository root in Git Bash, run:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts python plugins/ops/log-aware-agent-attribution/testdata/generate_expected.py
```

That is the exact command used to generate the checked-in expected files. If
your vault checkout is elsewhere, substitute the directory containing
`log_aware_token_efficiency_common.py`:

```sh
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="/path/to/your/vault/4_Project/Multica-Agent-Strategy/Scripts" python plugins/ops/log-aware-agent-attribution/testdata/generate_expected.py
```

The generator reads every `*.input.json` here and rewrites the matching
`*.expected.json` from `attribute_sessions_to_agent_tasks`. Inputs carry the
compact records the vault wrapper would have built, so nothing is read from
disk.

An input may also carry `python_session_lines`, which maps a session file name
to the synthetic JSONL text that session record was built from. The generator
rebuilds the record with `extract_session_usage` and refuses the fixture unless
the checked-in `session_records` entry is exactly that, so every embedded
session record is the Python shape rather than a hand-written approximation.
The port never reads this guard field.

The fixtures use synthetic sessions and payloads only: no real session ids, no
home or vault paths, Multica-shaped ids only (`dot-9001`, `issue-1`,
`agent-fixture-1`). They cover the reused vault test
`test_agent_task_collection_and_session_attribution` with the Multica
collection replaced by supplied `task_records`, plus:

- two tasks for one session path (`duplicate_session_task_links` 1, the later
  `completed_at` winning the join);
- an agent that only appears through in-window tasks (zero sessions, non-zero
  `window_task_count`, `null` cost and ratio fields);
- a failure-rate denominator of zero, with a missing status and kind falling
  back to `unknown`;
- an agent whose mapped task never completed, so both per-completion ratios are
  `null`;
- a provider and model falling back to `unknown`;
- `top_n` truncating `agent_summary` while the document totals keep every
  record;
- unmatched sessions ranked by tokens then cost, including a zero-token session
  whose compact row drops every empty field, and a document whose cost status
  is `partial`;
- unmatched sessions whose token and cost orders disagree (the cheapest session
  has the most tokens, the most expensive has the fewest), so the token-primary
  key and its cost tie-break show up in the retained `top_n` rows;
- empty `session_records` and `task_records`, which keep Python's integer `0`
  for `known_cost_usd`;
- a non-integer `total_tokens`, which Python rejects and the port reports as
  malformed input.

The Rust library and stdio binary are pure: they perform no file, shell,
network, Multica or Git operations. The parity test reads these fixtures from
the crate's `testdata/` directory only.
