# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run the command on its own line (Bash or PowerShell):

```sh
python plugins/ops/autopilot-failure-classification/testdata/regenerate.py \
  --implementation "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/autopilot_common.py"
cargo test -p agentmesh-ops-autopilot-failure-classification --test parity
```

The generator imports `autopilot_common.py` by path with `importlib`, so no
controller, Multica call, git command or release step runs. It changes into this
directory before generating, because the Python implementation opens the session
JSONL by path: keeping the path relative means the expected `session_file` value
is the same synthetic name the port receives, and no absolute vault path reaches
a fixture. Running it twice produces byte-identical files.

Every `*.expected.json` is the Python implementation's own return value for the
matching `*.input.json` request: the named function's return value, the
`FailureObservation.to_dict()` of `observe_autopilot_failure`, or the dict
`build_failure_feedback_event` returns. Nothing is written by hand.

The session inputs live next to the cases as `session-*.jsonl`. The port never
opens them: each `*.input.json` carries the same bytes inline as `session_text`,
and `tests/parity.rs` asserts that equality for every case.

## Pinned clock

Python's `observe_autopilot_failure` has no clock argument: the watchdog-detail
branch calls `autopilot_heartbeat.utc_now()`. For the watchdog cases only, the
generator replaces that function with the fixed instant `2026-07-12T01:00:00Z`,
which is also the `now` the request carries. Every other case leaves the module
untouched.

## Cases reused from `test_autopilot_failure_classification.py`

| Python test | Cases here |
| --- | --- |
| `test_summarize_stderr_collapses_and_truncates` | `summarize-collapses-and-truncates`, `summarize-truncates-long`, `summarize-empty` |
| `test_extract_exit_code_from_common_shapes` | `extract-exit-status`, `extract-exit-terminated-paren`, `extract-exit-none`, `extract-exit-explicit` |
| `test_analyze_session_progress_init_only_and_progress` | `analyze-session-init-only`, `analyze-session-with-progress` |
| `test_classify_provider_capacity` | `classify-provider-capacity` |
| `test_classify_provider_auth` | `classify-provider-auth` |
| `test_classify_extension_load` | `classify-extension-load` |
| `test_classify_runtime_offline` | `classify-runtime-offline` |
| `test_classify_watchdog_idle` | `classify-watchdog-idle` |
| `test_classify_issue_blocked_from_issue_status` | `classify-issue-blocked-from-issue-status` |
| `test_classify_pi_boot_from_init_only_session` | `observe-pi-boot-from-init-only-session` |
| `test_classify_unknown_for_empty_stderr_without_session` | `observe-unknown-for-empty-stderr-without-session` |
| `test_build_failure_feedback_event_is_compact` | `observe-extension-load-with-session`, `build-failure-feedback-event-is-compact` |
| `test_malformed_stderr_still_classifies_with_session_evidence` | `observe-malformed-stderr-still-classifies` |

Each Python test is also ported as a Rust test of the same name in
`tests/parity.rs`, so the pinned values are readable without opening a fixture.
The fixture inputs are synthetic: the provider and model names, the run IDs and
the issue key are invented, and the session records carry a `synthetic/` working
directory.

## Synthetic cases the Python tests imply but do not cover

- `summarize-collapses-carriage-returns`, `summarize-keeps-limit-boundary`: the
  record's own truncation is separate from the collapse, and the limit is a
  character count applied after collapsing.
- `extract-exit-explicit-unparsable`: an explicit value Python cannot cast falls
  through to the patterns instead of raising.
- `extract-exit-pattern-order`, `extract-exit-second-text`: pattern order and
  text order decide which code wins.
- `message-progress-*`: the user-content, assistant-usage, `toolCalls`,
  `tool_calls`, `toolResult` and unrelated-role rules.
- `analyze-session-malformed-lines`: a line that is not JSON and a line that is
  valid JSON but not an object both count as malformed.
- `analyze-session-missing-file`, `analyze-session-no-path`: the
  `session_file_missing` and `session_path_missing` warnings.
- `classify-issue-blocked-from-waiting-on-metadata`,
  `classify-issue-blocked-from-title-hint`,
  `classify-issue-blocked-from-body-frontmatter`,
  `classify-issue-blocked-from-evidence-pattern`,
  `issue-blocked-evidence-empty`, `issue-blocked-evidence-word-boundary`: the
  block-evidence branches, including `\bblocked\b` not matching `unblocked`.
- `classify-order-*`, `classify-init-only-branch`,
  `classify-init-only-with-extension-evidence`,
  `classify-unknown-for-empty-evidence`: one case per boundary of the
  classification order, which is the contract.
- `observe-watchdog-detail`, `observe-watchdog-detail-from-run-stderr`,
  `build-failure-feedback-event-watchdog-note`: the watchdog branch from the
  pinned clock, through the `watchdog_detail` record and its feedback note.
- `build-failure-feedback-event-defaults`: the event for a bare observation,
  with no issue key and no session evidence.
- `run-failure-evidence-combines`,
  `run-failure-evidence-stderr-falls-back-to-output`,
  `run-failure-evidence-empty`: the `(combined, error, stderr-or-output)`
  triple.
- `observe-explicit-exit-code-wins`: an explicit exit code outranks the pattern
  match.
- `classify-non-ascii-*`, `issue-blocked-evidence-non-ascii`,
  `summarize-truncates-non-ascii`, `observe-non-ascii-stderr`: multi-byte
  evidence is walked by character, so a Japanese message, the `…` that
  `summarize_stderr` appends and a full-width space inside `\s*` classify the
  way Python's `re` does instead of splitting a UTF-8 character.

## Line endings

Every file here is pinned to LF by `testdata/.gitattributes`, because
`session_text_matches_the_python_input_file` compares the session JSONL bytes
with the `session_text` each request inlines. Without the pin a Windows
checkout (`core.autocrlf=true`) would read CRLF and fail a match that is
really a line-ending conversion.
