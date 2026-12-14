# Parallel queue candidate planning seam

This crate ports the pure planning helpers of the vault's `work-queue-fanout.py`:
the `parallel-work-queues.json` policy check, the dependency gate, the source/PR
conflict test, the implementation-lane choice, the bounded per-role slot pick,
the job key and scope, the dispatch authorization guard, and the local-guard
classifier. An operator can see which review and blocked candidates the fanout
would pick from facts the caller already collected, without creating a job or
starting a run.

Python stays the authority for the queue. The `Fanout` class is deliberately not
ported: its Multica reads, journal and lock writes, issue creation and agent
dispatch stay with the vault controller. This crate has no writer at all.

## Request

One JSON object with a required `op`. Extra keys are ignored.

| `op` | Fields | Result |
| --- | --- | --- |
| `load_config` | `policy` (the parsed `parallel-work-queues.json`) | the policy, or the reason it is refused |
| `dependency_ready` | `issue`, `dependencies` (reference to the fetched issue) | `true`/`false` |
| `conflicts` | `left`, `right` (candidate rows) | `true`/`false` |
| `available_lane` | `choices`, `capacities`, `counts`, `implementation_lanes`, `free_lanes` | the lane name, or `null` |
| `pick_candidates` | `rows`, `active`, `slots` (default 5), `role_limits` | the selected rows |
| `job_key` | `row` | 32 hex characters |
| `job_scope` | `issue` | `{"id", "title", "description", "project_id", "parent_issue_id"}` |
| `job_authorized` | `job`, `record` | `true`/`false` |
| `local_guard_failure` | `reason` | `true`/`false` |

`dependencies` is the caller's `fetch`: a map from the Python `str(reference)` of
a `blocked_by_issue_ids` entry to the issue that lookup returned. A reference
with no entry is the unreadable lookup, which answers the `failed` decision
`dependency_status_unavailable` — the port never treats it as a cleared
dependency.

`implementation_lanes` is `implementation_lanes()` (the primary writer lanes
followed by the active free lanes) and `free_lanes` is
`is_free_implementation_lane()`. Recognition includes draining free lanes, so a
free name that is not in `implementation_lanes` is still free; it simply has no
position in the implementation order.

A request that does not match the shape above is `invalid_request` with the
kit's exit code 2 and no side effect.

## Decisions

`load_config` refuses with Python's own strings: `invalid_parallel_queue_policy`
when `schema_version` is not 1 or `max_per_role` is not 5, and
`invalid_parallel_queue_role_limits` when the roles are not exactly `review` and
`blocked` with `max_concurrent_tasks` 4 and 5.

`dependency_ready` fails closed. A `blocked_by_issue_ids` or `blocked_by_local`
value that is not a string or an array, a text value that starts with `[` but
does not parse to an array, an id-less row that still has local refs, and any
dependency whose status is not `done` or `completed` — a cancellation included —
all answer `false`.

`conflicts` is the same non-empty `url`, or the same `project_id` when either
side has no `url`.

`available_lane` sorts the choices the way Python sorts them: non-free lanes
first in their implementation order, free lanes after them, a lane with no
position last. It skips `OpenCode Free Implementation Runner` and any lane whose
count reached its capacity, and a lane with no capacity entry gets 0 when it is
an implementation lane (fail closed) and 1 when it is not.

`pick_candidates` counts the active rows that consume a slot per role, keeps the
`ready` rows in order, stops each role at `min(slots, role_limits[role])`, and
excludes a row whose source id is already taken or whose PR/project conflicts
with a row it already selected or with an active job.

`job_key` is the first 32 hex characters of the SHA-256 over the `role`,
`source_id`, `project_id`, `url`, `head`, `fingerprint` and
`review_input_sha256` projection, serialized with sorted keys, Python's default
separators and `ensure_ascii=True`, so the same job keys the vault controller.

`job_authorized` requires the journal scope, the recorded agent, AI work in
`parallel-queue-worker-v1`, the recorded source, `pr_required` and `pr_allowed`
both exactly false, no member assignee, and none of the ten forbidden flags set.

`local_guard_failure` names the fanout's own stale-source guard set, and treats a
`fanout_review_guard:` reason that says nothing about an unknown, unavailable,
incomplete or auth cause as local.

`bookkeeping_hold` is not ported: it answers the reconcile crate's `admin_hold`,
which is not part of this module. A caller that computed the hold keeps it on the
row it hands to `pick_candidates` (`ready`).

## Ported differences

A shape Python would crash on is a request this port refuses, and every answer is
the Python answer for the shapes above:

- a `roles` value that is not an object is `invalid_parallel_queue_role_limits`
  instead of a `TypeError`;
- a fetched dependency that is not an object, and a `job`/`record`/row that is not
  an object, are `invalid_request` instead of an `AttributeError`;
- `job_key` reads the scoped projection as strings, integers, booleans and null.
  Python's float spelling is not reproduced, so a float or a nested container in
  a scoped field is `invalid_request` rather than a different digest;
- `counts`, `capacities` and `role_limits` are read as numbers (a boolean counts
  as 0/1) and `role_limits` as integers; Python compares or slices whatever it is
  given and raises `TypeError` on a string;
- `str(ref)` for `dependency_ready` renders a float with Rust's spelling, so a
  non-string reference wider than a JSON string stays a documented edge;
- Python's `json.loads` in `metadata()` accepts `NaN`/`Infinity`; such text stays
  the string here;
- `str.strip()` in `metadata()` uses Python's whitespace set, which also holds
  `U+001C`-`U+001F`; a value padded with those keeps its padding here.

## Checks

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p agentmesh-ops-work-queue-fanout --test parity
```

`cargo test` needs no Python: the fixtures in `testdata/` are the vault module's
own answers, and `testdata/README.md` records the command that produced them.
