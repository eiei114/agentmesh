"""Generate member-resume parity pairs from the vault Python oracle.

The generator calls only `NativeRecovery.member_resumes`. It never imports the
sweeper, never reads an Issue, a timeline or a comment from Multica, and never
writes a marker, comment, assignment or status. Every value below is synthetic.
"""

import importlib
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(sys.argv[1]).resolve()))
native = importlib.import_module("native-blocked-recovery")

OUT = Path(__file__).resolve().parent
RESUME = native.RESUME
CYCLE = native.CYCLE

BLOCK_AT = "2026-11-18T12:00:00+00:00"
MARKER_AT = "2026-11-18T12:30:00+00:00"
HANDOFF_AT = "2026-11-18T13:00:00+00:00"


def marker_body(**fields):
    body = {"cycle": 1, "block_event": "block-1", "permitted_repairs": 2}
    body.update(fields)
    return json.dumps(body, ensure_ascii=False)


def marker(prefix=RESUME, raw=None, **fields):
    return prefix + (raw if raw is not None else marker_body(**fields))


def status(eid, at, actor_type="member", origin="blocked", target="todo"):
    return {
        "id": eid,
        "actor_type": actor_type,
        "created_at": at,
        "details": {"from": origin, "to": target},
    }


def block(eid="block-1", at=BLOCK_AT, actor_type="agent"):
    return status(eid, at, actor_type, "started_2", "blocked")


def handoff(eid="handoff-1", at=HANDOFF_AT, actor_type="member"):
    return status(eid, at, actor_type)


def note(content, author_type="member", at=MARKER_AT, cid="c1"):
    return {"id": cid, "author_type": author_type, "created_at": at, "content": content}


def emit(name, timeline, comments):
    request = {"timeline": timeline, "comments": comments}
    try:
        pairs = native.NativeRecovery.member_resumes(timeline, comments)
    except AttributeError as exc:  # pragma: no cover - documents a shape boundary
        raise SystemExit(f"{name}: Python raised {exc!r}; this case is not a decision")
    expected = [{"event": event, "marker": found} for event, found in pairs]
    for suffix, doc in [("input", request), ("expected", expected)]:
        (OUT / f"{name}.{suffix}.json").write_text(
            json.dumps(doc, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )


single_block = [block()]

# Valid marker/handoff pairs, one per prefix.
emit("resume-valid", single_block + [handoff()], [note(marker(RESUME))])
emit("cycle-valid", single_block + [handoff()], [note(marker(CYCLE))])
emit("cycle-valid-minimum", single_block + [handoff()], [note(marker(RESUME, cycle=1))])

# A comment may carry the marker in `body` when `content` is absent or empty.
emit(
    "marker-in-body",
    single_block + [handoff()],
    [{"id": "c1", "author_type": "member", "created_at": MARKER_AT, "body": marker(RESUME)}],
)

# Stable order: comments arrive out of order, output sorts by handoff time.
emit(
    "ordered-pairs",
    [
        block("block-2", "2026-11-18T15:00:00+00:00"),
        block("block-1"),
        handoff("handoff-2", "2026-11-18T16:00:00+00:00"),
        handoff("handoff-1"),
    ],
    [
        note(marker(RESUME, block_event="block-2"), at="2026-11-18T15:30:00+00:00", cid="c2"),
        note(marker(RESUME), cid="c1"),
    ],
)

# Original fields survive: the event keeps its extra keys and the marker its
# decision references.
emit(
    "preserved-fields",
    [dict(block(), summary="owner blocked at the repair cap"), dict(handoff(), run="run-1")],
    [
        note(
            marker(
                RESUME,
                decision_comment="decision-1",
                decision_run="run-1",
                assessor_id="assessor",
            )
        )
    ],
)

# Marker payloads Python rejects.
emit("invalid-json", single_block + [handoff()], [note(CYCLE + "{not json")])
emit("non-object-marker", single_block + [handoff()], [note(CYCLE + "[1, 2, 3]")])
emit("cycle-zero", single_block + [handoff()], [note(marker(RESUME, cycle=0))])
emit("cycle-float", single_block + [handoff()], [note(marker(RESUME, cycle=1.0))])
emit("cycle-bool", single_block + [handoff()], [note(marker(RESUME, cycle=True))])
emit("cycle-string", single_block + [handoff()], [note(marker(RESUME, cycle="1"))])
emit(
    "cycle-missing",
    single_block + [handoff()],
    [note(RESUME + json.dumps({"block_event": "block-1", "permitted_repairs": 2}))],
)
emit("permitted-repairs-three", single_block + [handoff()], [note(marker(RESUME, permitted_repairs=3))])
emit(
    "permitted-repairs-float-two",
    single_block + [handoff()],
    [note(marker(RESUME, permitted_repairs=2.0))],
)
emit("permitted-repairs-bool", single_block + [handoff()], [note(marker(RESUME, permitted_repairs=True))])
emit(
    "permitted-repairs-missing",
    single_block + [handoff()],
    [note(RESUME + json.dumps({"cycle": 1, "block_event": "block-1"}))],
)
emit("block-event-empty", single_block + [handoff()], [note(marker(RESUME, block_event=""))])
emit("block-event-null", single_block + [handoff()], [note(marker(RESUME, block_event=None))])

# Block references a member did not resume from.
emit("block-event-missing", single_block + [handoff()], [note(marker(RESUME, block_event="block-9"))])
emit(
    "stray-block-reference",
    single_block + [handoff(), status("in-review-1", HANDOFF_AT, "agent", "started_2", "in_review")],
    [note(marker(RESUME, block_event="in-review-1"))],
)

# Two entries share the block id; Python's generator keeps looking past the
# first one until it finds the `blocked` status change.
emit(
    "duplicate-block-ids",
    [
        status("block-1", "2026-11-18T11:00:00+00:00", "agent", "todo", "started_2"),
        block(),
        handoff(),
    ],
    [note(marker(RESUME))],
)

# Wrong actors and wrong status directions.
emit("wrong-comment-actor", single_block + [handoff()], [note(marker(RESUME), author_type="agent")])
emit("wrong-event-actor", single_block + [handoff(actor_type="agent")], [note(marker(RESUME))])
emit(
    "handoff-wrong-direction",
    single_block + [status("handoff-1", HANDOFF_AT, origin="todo", target="blocked")],
    [note(marker(RESUME))],
)
emit(
    "block-never-blocked",
    [status("block-1", BLOCK_AT, "agent", "started_2", "todo")] + [handoff()],
    [note(marker(RESUME))],
)

# Ordering gates around the marker comment. The handoff must be at or after
# the marker's second, and the block status change must not follow it.
emit("handoff-at-marker-second", single_block + [handoff(at=MARKER_AT)], [note(marker(RESUME))])
emit("handoff-one-second-before", single_block + [handoff(at="2026-11-18T12:29:59+00:00")], [note(marker(RESUME))])
emit("block-after-marker", [block(at="2026-11-18T13:00:00+00:00"), handoff()], [note(marker(RESUME))])
emit(
    "earliest-handoff-wins",
    single_block
    + [handoff("handoff-late", "2026-11-18T14:00:00+00:00"), handoff("handoff-early")],
    [note(marker(RESUME))],
)

# Two accepted markers pair with the one handoff each, in handoff order.
emit(
    "duplicate-markers",
    single_block + [handoff()],
    [note(marker(RESUME)), note(marker(CYCLE), cid="c2")],
)
emit(
    "details-missing",
    [{"id": "block-1", "actor_type": "agent", "created_at": BLOCK_AT},
     {"id": "handoff-1", "actor_type": "member", "created_at": HANDOFF_AT, "details": {"from": "blocked"}}],
    [note(marker(RESUME))],
)

# Content that is not a marker.
emit("plain-comment", single_block + [handoff()], [note("Resuming after the member fix.")])
emit("prefix-without-space", single_block + [handoff()], [note("NATIVE_REPAIR_CYCLE{}")])

# Naive and aware timestamps cannot be compared: Python raises `TypeError`, which
# the method catches, so that comment is skipped. Two naive values do compare.
emit(
    "naive-event-versus-aware-marker",
    single_block + [handoff(at="2026-11-18T13:00:00")],
    [note(marker(RESUME))],
)
emit(
    "naive-marker-versus-aware-event",
    single_block + [handoff()],
    [note(marker(RESUME), at="2026-11-18T12:30:00")],
)
emit(
    "naive-marker-and-naive-event",
    [block(at="2026-11-17T12:00:00"), handoff(at="2026-11-18T13:00:00")],
    [note(marker(RESUME), at="2026-11-18T12:30:00")],
)
emit(
    "naive-block-and-aware-marker",
    [block(at="2026-11-17T12:00:00"), handoff()],
    [note(marker(RESUME))],
)

# Timestamps the controller could not parse.
emit("unparsable-comment-timestamp", single_block + [handoff()], [note(marker(RESUME), at="not-a-timestamp")])
emit("unparsable-event-timestamp", single_block + [handoff(at="not-a-timestamp")], [note(marker(RESUME))])
emit(
    "missing-comment-timestamp",
    single_block + [handoff()],
    [{"id": "c1", "author_type": "member", "content": marker(RESUME)}],
)
