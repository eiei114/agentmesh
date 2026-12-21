# OKF decision contract

This crate ports `okf_decision_contract.py`: the shared normalization contract
for Any Decision Record frontmatter. It derives a validated lifecycle status,
kind, author, review state, adoption mode, impact and reference lists from
explicit or legacy fields. Python remains authoritative until a separate owner
decision switches a caller.

Ported: the six value sets (`DECISION_STATUSES`, `DECISION_KINDS`,
`RECORDED_BY`, `REVIEW_STATUSES`, `ADOPTION_MODES`, `IMPACT_VALUES`),
`DecisionContractError`, `_token`, `_string_tuple`, `_decision_status`,
`normalize_decision_metadata` and `serves_default`. Shadow wiring and the
vault callers stay in the vault.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `normalize_decision_metadata` | `frontmatter` (object) | the metadata object (`decision_status`, `decision_kind`, `recorded_by`, `review_status`, `adoption_mode`, `impact`, `source_refs`, `supersedes`) |
| `serves_default` | `metadata` (object) | `true` only when `decision_status` is the string `adopted` |
| `_decision_status` | `frontmatter` (object) | `{"decision_status": ...}` |
| `_string_tuple` | `value` | `{"values": [...]}` |

Field names match the Python dict keys, so a shadow comparison is a plain JSON
comparison (Python tuples are JSON arrays). A request that is not an object, an
unknown `op`, or a missing or mistyped field returns `{"error": {"kind":
"invalid_request", ...}}`. A Decision Record validation failure (Python's
`DecisionContractError`) returns `{"error": {"kind": "failed", "message": ...}}`
with Python's exact message, for example `invalid decision_status: maybe` or
`candidate Decision Record must use adoption_mode: candidate`.

## Rules worth pinning

- `_token` strips, lowercases, then replaces `-` and space with `_`.
- An explicit non-blank `decision_status` wins (`approved` → `adopted`,
  `ready`/`proposed` → `candidate`) and must be valid. Otherwise the legacy
  `status` is mapped; any other or missing value defaults to `adopted`.
- `recorded_by` defaults to `human` only when the key is missing; an explicit
  `null` fails as `invalid recorded_by: None`.
- Blank `review_status` is `unreviewed` for `ai`/`system`, else `reviewed`.
- Blank `adoption_mode` is `candidate` for a candidate, else `auto` for
  `ai`/`system`, else `human`. A candidate must use `candidate`; an adopted
  record must not. Rejected, deferred and superseded records are not guarded.
- `source_refs` / `supersedes` keep order and duplicates, drop blank entries and
  read a dict item as `value`, else `target`, else `path`.

## Type boundary

Token fields (`decision_status`, `status`, `decision_kind`, `recorded_by`,
`review_status`, `adoption_mode`, `impact`) must be strings or `null`; Python's
`str()` coercion of other types is not reproduced, so they return
`invalid_request`. `source_refs`/`supersedes` and list items may be strings,
integers or booleans (`str()` of those is reproduced, e.g. `True`, `None` for a
`null` item); floats and nested lists are `invalid_request`. `_string_tuple`
requires the `value` key (it may be `null`). `lower()` uses Rust's Unicode
lowercasing, which matches Python for the ASCII values these fields carry.

The library and binary are pure: no file, clock, process, network or Multica
access, and no environment-dependent default.
