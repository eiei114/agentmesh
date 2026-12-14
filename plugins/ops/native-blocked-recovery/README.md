# Native member-resume evidence parsing

This crate ports `NativeRecovery.member_resumes` from the vault's
`native-blocked-recovery.py`. Python stays authoritative for the Windows
blocked sweeper until a separate owner decision switches the controller; this
crate only reproduces the read-only decision.

The Python method answers one question: which member markers may be adopted as
repair-cycle resumes? It reads only the supplied status timeline and comment
list and returns the accepted `(event, marker)` pairs. It writes no marker, no
comment, no metadata, no assignment and no status, and changes no workflow
gate. The port keeps that boundary:

- no command list, retry, dispatch, assignment or status change is produced;
- no Multica CLI, git, filesystem or network access happens inside the crate;
- the same request answers the same result with no clock and no environment.

## Request

One JSON object:

| Field | Type | Meaning |
| --- | --- | --- |
| `timeline` | array of objects | `multica issue timeline` status-change entries |
| `comments` | array of objects | `multica issue comment list` entries |

Entries are passed through unchanged; extra keys are preserved in the result.
A field Python would have read is required only where Python reads it, so each
fixture carries the minimum its decision needs.

## Decision

For every comment:

1. Its text is the first truthy of `content`, `body`, then `""`.
2. Its marker prefix is `NATIVE_RECOVERY_RESUME ` or `NATIVE_REPAIR_CYCLE `
   (each with its trailing space). Anything else is not a marker.
3. The comment author must be a member (`author_type == "member"`).
4. The text after the prefix must parse as JSON and be an object whose `cycle`
   is an `int` of at least 1 (`type(value) is int`: `true` is not, `1.0` is
   not), whose `permitted_repairs` compares equal to 2 (so `2.0` is accepted),
   and whose `block_event` is truthy.
5. The comment's `created_at` must parse.
6. The earliest timeline entry that is a member handoff at or after that
   timestamp is the resume event. A handoff is a member entry whose `details`
   is `{"from": "blocked", "to": "todo"}`.
7. A timeline entry with the marker's `block_event` id and `details.to ==
   "blocked"` must exist and its `created_at` must compare `<=` the comment's
   `created_at`. Python compares those two values as raw strings.
8. Accepted pairs are sorted by the handoff's `created_at`.

Python's error handling is part of the contract and is reproduced:

- an unparsable marker, a missing key or a wrong type skips the comment;
- an entry whose `details` is present but not an object raises
  `AttributeError`, which Python does not catch for the comment that reaches it,
  so the request is rejected with `invalid_request` instead of answered;
- comparing a naive with an aware timestamp raises `TypeError`, which Python
  catches, so that comment is skipped.

The crate also rejects a marker `cycle` or `permitted_repairs` literal beyond
the 64-bit integer range with `invalid_request`, because Python would treat it
as an unbounded `int` while this port cannot distinguish it from a float Python
rejects. Reporting the boundary is preferred to silently dropping a resume
Python would adopt.

## Result

The JSON array Python returns, one `{"event", "marker"}` object per accepted
resume, with the original entry and marker fields unchanged. An empty array
means no member marker is adoptable; it is never authorization to resume, write
metadata or change a status.

See `testdata/README.md` for the exact command that generated the checked-in
expected files.
