# Blocked recovery parity fixtures

These pairs use synthetic policy and issue metadata only. From the repository
root, regenerate the expected results with the original Python source (Git Bash):

```bash
python -B plugins/ops/blocked-recovery-common/testdata/regenerate.py "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
```

The generator replaces only Python's disk policy loader with the fixture's
`sweeper` object. It calls the original `owns_blocked` and `assessment_context`
functions, including the latter's real metadata accessor. It writes only the
expected files here and does not load live blocked recovery policy or call Multica.

```bash
cargo test -p agentmesh-ops-blocked-recovery-common --test parity
```

The test suite compares all pairs with `agentmesh_ops_kit::check_parity`, then
checks the binary against the same pairs and rejects malformed wire requests.
`check_parity` compares parsed `serde_json::Value` documents, which store
numbers as `f64`, so the same rounding on both sides would compare equal: the
large-integer cases therefore also check the library result and stdout as raw
text, where `18446744073709551617` and the 30-digit
`wide-integer-serialized-context` value have to appear unchanged.

## JSON stdio contract

Send one JSON object and close stdin; the binary writes one JSON result.

| `op` | Required argument | Result |
| --- | --- | --- |
| `owns_blocked` | `policy`: the already-loaded policy object | `true` only if `sweeper.enabled` is boolean `true` and `sweeper.writer` is exactly `windows-tick`; otherwise `false`. |
| `assessment_context` | `issue`: an issue object with optional `metadata`, or a wrapper with an object-valued `issue` | The unchanged decoded `blocked_recovery_context` object if its writer is `windows-tick`, its mode is `assess`, and `routed_agent` is `Pi Blocked Recovery Luna Assessor`; otherwise `null`. Serialized metadata maps and values are decoded as in Python. |

Negative decisions are successful results (exit 0); malformed wire requests
use the shared kit's `invalid_request` result (exit 2).

## Library entry points

| Function | Input | Output |
| --- | --- | --- |
| `owns_blocked` | the already-loaded `policy` object as a `Value` | `bool` |
| `assessment_context` | the issue object as a `Value` | `Option<Json>`: the decoded context text, unchanged |
| `handle_json` | the whole request as raw text | `Json`, so numbers are never parsed |
| `handle` | the whole request as a `Value` | `Value`, for `check_parity` only |

`Json::as_str` is the exact decoded text; `Json::to_value` rounds numbers the
same way `Value` does. A context supplied as a JSON string keeps wide integers
through `assessment_context`. A context supplied inline has already lost them
inside the caller's `Value`, so send such a request through `handle_json`.

## Deviation from the run_stdio convention

`docs/python-migration-v0.md` pairs every port crate with
`agentmesh_ops_kit::run_stdio`. This crate keeps that contract (one request in,
one result and a newline out, the same error envelope and exit codes) but reads
and writes raw JSON, because `run_stdio` hands the handler a
`serde_json::Value` and would round `18446744073709551617` before dispatch,
breaking both the unchanged-context requirement and the fixtures above. The kit
is owned by the coordinator lane, so it is unchanged here. The source Issue for
this port records the exception; `src/main.rs` repeats the reason.

The Rust crate reads no policy files and is not wired into any controller.
Python remains authoritative.
