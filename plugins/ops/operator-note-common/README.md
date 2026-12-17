# Operator note common

This crate ports the decision core of `operator_note_common.py`: whether an
operator note may be posted visibly on an assigned issue without re-triggering
its runs, the exact non-triggering comment, and the plan of metadata,
cancellation and unassign writes. Python remains authoritative until a separate
owner decision switches the controller.

Nothing here touches the filesystem, the Multica CLI, the network, a process or
the clock. The caller passes the issue, the runs JSON it already read and an
explicit `generated_at`; a thin wrapper performs the planned writes.

## Request shape

One JSON object with an `op` string, through `agentmesh_ops_kit::run_stdio`:

| Operation | Request fields | Result |
| --- | --- | --- |
| `issue_has_assignee` | `issue` | `{"has_assignee"}` |
| `visible_comment_allowed` | `issue`, `unassign_first` | `{"allowed", "reason"}` |
| `format_operator_note_visible_comment` | `kind`, `body`, `source`, `generated_at`, `extra_lines?` | `{"comment"}` |
| `record_operator_note_metadata` | `kind`, `body`, `source`, `generated_at`, `extra_metadata?` | `{"metadata": [[key, value], ...]}` |
| `cancel_non_terminal_runs` | `runs` | `{"cancelled_runs"}` |
| `apply_operator_note` | `issue`, `kind`, `body`, `source`, `visible_comment`, `unassign_first`, `runs`, `generated_at`, `extra_metadata?`, `extra_visible_lines?` | the dict Python returns |
| `plan_operator_note` | same as `apply_operator_note` | `{"result", "steps"}` |

`extra_metadata` is an ordered list of `[key, value]` string pairs so the order
is observable; like a Python `dict`, a repeated key keeps its first position and
its last value. `plan_operator_note` also lists the writes in Python's order:
`cancel_task`, `unassign`, `metadata_set` and `comment_add` steps.

A request that is not an object, has an unknown `op`, or has a field of the
wrong type is `invalid_request`. Python's `ValueError`/`RuntimeError`
(`unsupported operator note kind: <kind>` and the visible-comment refusal) and
the exceptions it raises for malformed run entries are `failed` with Python's
message text.

## Known boundaries

- Object members inside container values rendered with Python `repr` (a list
  or dict `id`) follow serde_json's sorted key order, not insertion order.
- Integers beyond 64 bits and non-finite numbers are not modelled.
