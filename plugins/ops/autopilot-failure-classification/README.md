# Autopilot failure classification

This crate ports the failure-classification half of `autopilot_common.py`, from
`summarize_stderr` through `build_failure_feedback_event`. It is offline and
read-only: it does not call Multica, run git, open a file or read the clock, and
it does not replace the Python caller.

The stdio binary reads one JSON object with `op` and the named arguments below,
and writes the operation's JSON result directly. For example
`{"op":"summarize_stderr","text":"a\n\nb"}` returns `"a b"`.

| `op` | Arguments | Result |
| --- | --- | --- |
| `summarize_stderr` | `text`, optional `limit` (240) | Collapse every non-blank line to one space-joined line, then truncate to `limit - 1` characters plus `…`. Empty text returns `""`. |
| `extract_exit_code` | `texts`, optional `explicit` | `explicit` wins when Python's `int()` can cast it; otherwise the first `EXIT_CODE_PATTERNS` match in the first non-empty text; otherwise `null`. |
| `message_has_progress` | `message` | Whether one session message carries progress. |
| `analyze_session_progress` | optional `session_path`, optional `session_text` | The compact session progress record. |
| `issue_blocked_evidence` | optional `issue`, `evidence_text` | Whether a blocked status, block metadata, a block hint in the issue text, or an `ISSUE_BLOCKED_PATTERNS` match says the issue is blocked. |
| `classify_failure_code` | `evidence_text`, optional `issue`, optional `session_progress` | One failure code. |
| `run_failure_evidence` | optional `run` | `[combined, error, stderr-or-output]`. |
| `observe_autopilot_failure` | `run` and the optional arguments below | The whole failure observation. |
| `build_failure_feedback_event` | `observation`, `controller`, `ts`, optional `project_key` (`workspace`), `run_source` (`autopilot`), `issue_key` | The compact feedback event. |
| `summarize_watchdog_failure_note` | `detail` | The one-line watchdog note the event carries. |

`observe_autopilot_failure` also reads optional `issue`, `stderr`, `exit_code`,
`session_path`, `session_text`, `run_messages`, `heartbeat_lines` and `now`.
The metadata helpers it needs (`metadata`, `parse_metadata_value`) stay in the
`agentmesh-ops-autopilot-common` crate, and the watchdog analysis stays in
`agentmesh-autopilot-heartbeat`; this crate calls both instead of copying them.

## Classification order is the contract

`classify_failure_code` checks, in this order: `issue_blocked`, `watchdog_idle`,
`runtime_offline`, `extension_load`, `provider_auth`, `provider_capacity`, then
the `init_only` branch (`extension_load` else `pi_boot`), else
`unknown_failure`. Swapping two checks silently renames failures, so
`tests/parity.rs` pins one boundary of that order per assertion
(`classification_order_is_pinned`) in addition to the fixtures.

The pattern sets are also order-sensitive and are kept in the Python module's
order and shape: `EXIT_CODE_PATTERNS`, `ISSUE_BLOCKED_PATTERNS`,
`WATCHDOG_IDLE_PATTERNS`, `RUNTIME_OFFLINE_PATTERNS`, `EXTENSION_LOAD_PATTERNS`,
`PROVIDER_AUTH_PATTERNS`, `PROVIDER_CAPACITY_PATTERNS` and
`INIT_ONLY_RECORD_TYPES`.

## Boundaries

Python stays the authority. Where the port cannot reproduce it exactly it says
so instead of approximating:

- **No regex dependency.** `[workspace.dependencies]` has no `regex` entry, and a
  new third-party dependency is a serial change, so each Python pattern is
  spelled out as a token sequence (`Token`, `Pattern`) matched by a hand-written
  matcher. `(?i)` is the lowercased haystack, `.*` never crosses a newline, and
  `\b`, `\s*`, `(?:_| )` and alternation keep their Python meaning. The scan
  only visits `char` boundaries, so multi-byte evidence (a Japanese message, or
  the `…` that `summarize_stderr` appends) matches the same way Python's `re`
  does. `\d+` reads
  ASCII digits only; non-ASCII decimal digits, which Python's `int()` would also
  accept, are out of scope.
- **No clock.** Python defaults `build_failure_feedback_event`'s `ts` to
  `now_jst().isoformat()` and reads the system clock inside the watchdog-detail
  branch of `observe_autopilot_failure`. The port requires `ts`, and requires
  `now` (RFC 3339) only when the evidence shows watchdog-idle activity. A
  request that reaches that branch without `now` is rejected rather than
  silently timestamped.
- **No file access.** `analyze_session_progress` takes the decoded session text
  as `session_text`; `null` stands for a missing file, and the session path is
  echoed as opaque data. Python's `read_text(encoding="utf-8",
  errors="replace")` happens in the caller.
- **Scalar text only.** Where Python calls `str()` on a run, issue or session
  field, the port accepts a string, number, boolean or null and rejects a JSON
  list or object with `invalid_request` instead of approximating Python's
  `repr`. Non-finite floats and arbitrary-precision integers are likewise not a
  lossless wire format here.
- **JSONL tolerance is kept.** A blank line is not counted; a line that is not
  JSON, or that is valid JSON but not an object, counts as malformed and is
  skipped, exactly as Python does.

The JSON boundary is `serde_json::Value`. See
[fixture regeneration](testdata/README.md) for the generator command and the
Python tests each case reuses.
