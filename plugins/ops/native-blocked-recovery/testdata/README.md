# Member-resume parity fixtures

Each input is one request: a synthetic status `timeline` and comment list in the
shape `member_resumes(timeline, comments)` reads. The expected document is the
list of `{"event", "marker"}` pairs that
`native-blocked-recovery.py::NativeRecovery.member_resumes` returns for it.

The generator imports that module and calls only `member_resumes`. It never
imports the sweeper, never constructs `NativeRecovery`, never reads a live Issue,
timeline or comment, and never writes a marker, comment, metadata, assignment or
status. Cases mirror the vault's `test-native-blocked-recovery.py` marker
construction (`cycle`, `block_event`, `permitted_repairs`) and reuse synthetic
values only: no real IDs, paths, credentials or artifacts appear.

From the repository root in Git Bash, the exact command used was:

```sh
PYTHONDONTWRITEBYTECODE=1 python -B plugins/ops/native-blocked-recovery/testdata/generate_expected.py "/c/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
```

If the vault checkout is elsewhere, pass its `4_Project/Multica-Agent-Strategy/Scripts`
directory holding `native-blocked-recovery.py`. The generator needs Python only;
it writes no state and touches no network. Then run:

```sh
cargo test -p agentmesh-ops-native-blocked-recovery --test parity
```

The Rust tests compare the library with `check_parity` and separately exercise
the same inputs over stdio, so the checked-in pairs need neither the vault nor
Python once generated.

## Cases

| Case | What it pins |
| --- | --- |
| `resume-valid`, `cycle-valid` | both marker prefixes are accepted |
| `cycle-valid-minimum` | only `cycle`, `block_event` and `permitted_repairs` are required |
| `marker-in-body` | `text()` falls back to the comment `body` |
| `ordered-pairs`, `duplicate-markers` | accepted pairs follow the handoff order |
| `earliest-handoff-wins` | the first matching handoff is the resume event |
| `preserved-fields` | original event and marker fields survive unchanged |
| `invalid-json`, `non-object-marker` | a marker that is not a JSON object is skipped |
| `cycle-zero`, `cycle-float`, `cycle-bool`, `cycle-string`, `cycle-missing` | `type(cycle) is int` and `cycle >= 1` |
| `permitted-repairs-three`, `permitted-repairs-float-two`, `permitted-repairs-bool`, `permitted-repairs-missing` | `permitted_repairs == 2` under Python numeric comparison |
| `block-event-empty`, `block-event-null`, `block-event-missing` | a falsy or unknown block reference rejects the marker |
| `stray-block-reference` | a block id bound to a non-`blocked` status change is rejected |
| `duplicate-block-ids` | a later entry with the same block id is still considered |
| `wrong-comment-actor`, `wrong-event-actor` | only member markers and member handoffs count |
| `handoff-wrong-direction`, `block-never-blocked`, `details-missing` | the `details` direction gates |
| `handoff-at-marker-second`, `handoff-one-second-before` | the handoff must be at or after the marker |
| `block-after-marker` | the block status change may not follow the marker |
| `naive-event-versus-aware-marker`, `naive-marker-versus-aware-event` | Python's `TypeError` skips that comment |
| `naive-marker-and-naive-event`, `naive-block-and-aware-marker` | two naive values still compare, and the block gate stays textual |
| `unparsable-comment-timestamp`, `unparsable-event-timestamp`, `missing-comment-timestamp` | unparsable timestamps short-circuit to no pair |
| `plain-comment`, `prefix-without-space` | only the exact marker prefixes count |

Events keep only `id`, `actor_type`, `created_at` and `details`; the port
returns the entry as supplied, so no field is added or dropped.
