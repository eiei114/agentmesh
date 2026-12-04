# Log-aware recommendation ranking parity fixtures

Expected files are generated from the vault's read-only
`log_aware_token_efficiency_common.py` implementation. From the AgentMesh
repository root in Git Bash, run:

```sh
PYTHONDONTWRITEBYTECODE=1 python plugins/ops/log-aware-recommendations/testdata/generate_expected.py /c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/log_aware_token_efficiency_common.py
```

That is the exact command used to generate the checked-in `*.input.json` and
`*.expected.json` files. If your vault checkout is elsewhere, pass the directory
path to that module instead.

The generator imports only that module. It builds every request, calls the
Python function the request's `op` names, asserts that the case still shows the
behaviour its name claims, and then writes both files. A fixture that stopped
covering its rule fails instead of quietly rewriting the expected value. Nothing
is read from disk beyond the fixture files, no path is created, and no
controller, wrapper, Multica call or `~/.multica` lookup runs.

## Requests

| `op` | Request fields | Result |
| --- | --- | --- |
| `nearest_rank_percentile` | `values`, `percentile` | integer |
| `summarize_work_unit_events` | `events` | aggregate object |
| `score_log_aware_recommendations` | `controller_summary`, optional `session_join`, `live_samples`, `daemon_health`, `work_unit_summary`, `agent_task_attribution`, `top_n` | recommendation list |

Field names are the Python keyword names, and a JSON `null` is Python's `None`;
an absent optional keyword is absent from the request.

## Data

Every fixture is synthetic: `alpha-controller`/`coderabbit-monitor` style
controller keys, `synthetic-agent-a` names, `DOT-900n` issue keys, no vault
path, no captured session text and no real issue id. The maps are the shape the
vault wrapper builds: `controller_summary` per controller with its counters and
cost fields, `live_samples.samples` rows with an optional `usage_mismatch`,
`daemon_health.log_counts` plus `findings`, the `summarize_work_unit_events`
document as `work_unit_summary`, and `agent_task_attribution` with
`agent_summary`, `matched_token_rate` and `window_error_code_counts`.

## Object key order

A request object reaches the crate as a `serde_json` map, which keeps keys
sorted, while Python keeps them in insertion order. Only two places turn object
iteration into list order: the per-controller pass over `controller_summary` and
the `window_error_code_counts` pass. The vault wrapper builds `controller_summary`
by iterating `sorted(controller_counts)`, which is that same order. The fixtures
therefore keep those two maps in sorted key order, and two recommendations that
land on the same `rank_key` keep that order in both implementations — see
`score-window-error-code-tie-keeps-key-order`. A tie can only reorder rows that
already share a `rank_key`.

The expected files were generated on Windows with Python 3.14. `check_parity`
compares JSON values, so key order and whitespace do not matter, but `1` and
`1.0` differ.
