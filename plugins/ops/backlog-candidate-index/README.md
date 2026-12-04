# Backlog Promoter candidate index

This crate ports `backlog_candidate_index.py`: the machine-local cache contract
two live scripts share. `select-backlog-promotions.py` refreshes and reads the
index, and `apply-backlog-promotions.py` repairs it after an authoritative
apply. The cache decides which backlog issues a promotion run may consider and
how long a previous answer stays usable, so a port that disagrees with Python
changes what gets promoted.

It is offline and pure. It never opens a file, calls `tempfile`, reads an
environment variable, looks at `Path.home()` or writes a payload. See
`docs/python-migration-v0.md` for the port conventions and
[fixture regeneration](testdata/README.md) for the Python command behind every
expected file.

## Why the write stays outside the crate

Python's `save_candidate_index` and `update_candidate_index_after_apply` both
write the cache. This crate returns the document the caller would write instead:

- `save_candidate_index` returns `payload` (the document) plus `state_counts`
  (Python's return value).
- `update_candidate_index_after_apply` returns `payload` (the repaired document,
  or `null` when nothing changed), the recomputed `state_counts` and Python's
  `changed` flag.

`update_candidate_index_after_apply` is documented as best-effort cache repair
after an authoritative apply, so the ordering that matters stays in the caller:
the vault wrapper repairs the cache only after the apply succeeded. That also
makes the "never create a missing cache" rule expressible without a filesystem
this crate cannot see. Python's `path.exists()` becomes the request's
`cache_exists` flag in both cache operations, and a flag that says the cache is
missing reports `miss` or `changed: false` whatever text the request carried.

## stdio

The binary reads one JSON request from stdin and writes one JSON result and a
newline. Success exits 0. A rejected request is a handled failure: stdout is
`{"error": {"kind": "failed", "message": "..."}}` and the exit code is 1, with
the same message on stderr. A request that is not JSON or does not match the
input shape exits 2.

`payload` is the cache text `path.read_text()` would have returned, or `null`
when the cache does not exist. `now` is an ISO-8601 datetime; the crate parses
and re-emits it, so `generated_at` keeps the offset the request supplied.

| `op` | Arguments | Result |
| --- | --- | --- |
| `index_contract` | none | `index_statuses`, `issue_fields` (the exact order) and `default_index_ttl_minutes`. |
| `candidate_state` | `issue` | The state: `human_owned`, `split_required`, `blocked`, `age_boosted` or `ready`. |
| `compact_issue` | `issue` | Only the non-`null` `ISSUE_FIELDS` values plus `candidate_index_state`. |
| `candidate_index_refresh_is_complete` | `early_stop_reason`, `statuses_scanned` | Boolean; true only with no early stop and both `INDEX_STATUSES` scanned. |
| `load_candidate_index` | `cache_exists`, `payload`, `now`, `ttl_minutes` | `rows`, `status` (`miss`/`invalid`/`stale`/`hit`), `age_seconds`, `state_counts`. |
| `save_candidate_index` | `now`, `issues` | `payload` and `state_counts`. |
| `update_candidate_index_after_apply` | `cache_exists`, `payload`, `promoted_issue_ids`, `age_boosted_issue_ids` | `payload`, `state_counts`, `changed`. |

## The precedence is the contract

`candidate_state` answers in a fixed order, and the order is what stops a
promotion run from moving work the owner reserved:

1. `metadata.work_owner == "human"` → `human_owned`;
2. `metadata.work_unit_split_required is true` → `split_required`;
3. status `blocked`, a truthy `metadata.waiting_on` or a truthy
   `metadata.blocked_reason` → `blocked`;
4. a blocked marker at a line start of the lowercased
   `title`/`description` → `blocked`;
5. `metadata.age_boosted is true` → `age_boosted`;
6. otherwise `ready`.

Two details are load-bearing. The marker is
`(?:^|\n)\s*(?:blocked|waiting on)\s*[:：]`, so it accepts the full-width colon
`U+FF1A` and a line start only — `this is blocked: by scope` on one line is not
a marker. And the metadata flags are tested for `is True` in Python, so a `1` or
a `"true"` is not the flag. A blocked issue stays blocked even after the age
boost raised it: `blocked` outranks `age_boosted`, not the other way round.

## The TTL decision

`load_candidate_index` reports `miss` before reading anything, then `invalid`
when the text is not a JSON object, when `schema_version` is not `1`, when
`generated_at` is missing or unparseable, or when the age cannot be computed at
all. It compares `max(0, int((now - generated_at).total_seconds()))` with
`max(0, ttl_minutes) * 60` and answers `stale` or `hit`; a `generated_at` in the
future clamps the age to `0` and is a `hit`. Only a `hit` returns rows. The
counts come back exactly as the document carried them and are never recomputed
on a load.

Python's equality quirks are kept, because a producer can reach them:
`1.0 == 1` and `True == 1`, so `schema_version: 1.0` and `schema_version: true`
both pass the gate, and `schema_version: false`, `2` or a missing key do not.

## Known boundaries

Deliberate divergences, none of which a real cache reaches:

- `datetime.fromisoformat` accepts more spellings than this port's parser. The
  port takes `YYYY-MM-DD`, an optional `T`/`t`/space separator, `HH:MM` with
  optional `:SS` and a fractional second, and an optional `±HH`, `±HHMM` or
  `±HH:MM` offset. Basic-format (`20260813T000000`), week and ordinal dates and
  second-level offsets are rejected, and so is a `Z` that is not in a trailing
  position; Python's `replace("Z", "+00:00")` is reproduced, so only trailing
  offsets survive in both.
- Non-string truthy `generated_at` values become `None` here. Python's `str()`
  of a number can spell a basic-format date (`20260813`), which this parser
  rejects.
- `py_text` matches Python's `str()` for scalars and falls back to compact JSON
  for arrays and objects, where Python falls back to `repr`. Only text that
  could carry a blocked marker is affected.
- `dict(payload.get("state_counts"))` accepts a list of key/value pairs here
  when the keys are strings, which is the shape Python accepts; a pair with a
  non-string key is reported as `invalid` instead of being copied.
- `datetime.isoformat()` drops a UTC offset that has seconds here, where Python
  spells `+05:30:30`.
- The age arithmetic is exact integer microseconds; Python goes through a
  `float` and loses precision beyond a few thousand years.
- A non-object entry in `save_candidate_index`'s `issues` is
  `invalid_request` (exit 2); Python raises `AttributeError` there.
