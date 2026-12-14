# Vault split-commit

This crate ports the entry-point shell of the vault's
`vault-split-commit.py` and the guard in `vault_persist_hook.py`. The
deterministic core already lives in `vault-steward` and `vault-split-plan`; this
slice adds only argv interpretation, the steward-call projection, exit-code
mapping, console rendering and the persist hook's default.

Python stays authoritative. The crate runs no Git command, reads no file,
writes no file, pushes nothing and calls no Multica API: the wrapper performs
the steward call and the stale audit, and passes their results in.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string:

| Operation | Request fields | Result |
| --- | --- | --- |
| `plan_invocation` | `args` (argv after the program name) | the steward-call projection, or `null` |
| `exit_code` | `result` (a steward result) | `0` or `1` |
| `render_text` | `result` (a steward result) | `{ "stdout", "stderr" }` |
| `render_audit_text` | `payload` (a `vault_stale_diff_audit` payload) | console text |
| `audit_exit_code` | `payload` (a `vault_stale_diff_audit` payload) | `0` or `1` |
| `persist_request` | `root`, `applied`, `push`, `trigger`, `record_feedback`, `paths`, `push_now` | the projection, or `null` |

## plan_invocation

Accepts every flag `parse_args()` defines: `--root`, `--dry-run`, `--apply`,
`--push`, `--push-now`, `--trigger`, `--path` (repeatable, order and duplicates
kept), `--co-author`, `--no-feedback`, `--audit-stale` and `--json`, in both the
`--flag value` and `--flag=value` forms.

The projection mirrors the `run_steward(...)` call in `main()`:

```json
{"root":"/synthetic/vault","dry_run":false,"apply":true,"push":false,
 "trigger":"","record_feedback":true,"push_now":false,"paths":null,
 "co_author":""}
```

`root` is `args.root.strip() or None`, so `--root ""` and `--root "   "` both
project `null`; `record_feedback` is `args.apply and not args.no_feedback`.
Without `--dry-run`, `--apply` or `--audit-stale` the request is rejected with
`{"error":{"kind":"invalid_request","message":"Specify --dry-run, --apply, or --audit-stale"}}`
and exit 2, as Python does before any root resolution. `--audit-stale` returns
from `main()` before the steward call, so it projects `null`; use
`render_audit_text` and `audit_exit_code` for that path.

## exit_code

`1` when the steward result has a truthy `error`, when `skipped_reason` starts
with `bucket count`, or when it starts with `refusing non-main`; otherwise `0`.
Near-misses such as `bucket_count differs` and `refusing to run on a dev branch`
stay `0`.

## render_text

Reproduces the print order exactly: `branch:`, `buckets: <len>`, one
`- <id> (<file_count> files) -> <message>` per bucket, an `excluded: ...` line
only when the list is non-empty, `commits:` plus `  <sha or "(dry-run)"> <message>`
per commit, `pushed: <target>`, the fixed `push_deferred: true (interval guard;
commits local)` line, `skipped: <reason>`, and the `error: <error>` line that
Python writes to stderr. A missing key, `null`, an empty list and an empty
string render like Python's truthiness checks.

## render_audit_text and audit_exit_code

`stale=<stale>`, `eligible_paths=<eligible_path_count>`, then
`- <path> (<age_hours>h)` per `stale_paths` entry; the exit code is `1` when
`stale` is truthy, else `0`. The payload is an input field, so this crate has no
dependency on a stale-audit crate.

## persist_request

`null` when `applied` is false. Otherwise `apply` is forced `true`, `root`
becomes `str(root)` or `null`, and the hook's defaults fill what the caller
omits: `push: true`, `trigger: "script"`, `record_feedback: true`,
`push_now: false`, `paths: null`, `dry_run: false`, `co_author: ""`.

## Tests

`tests/parity.rs` compares the library and the stdio binary with fixtures in
`testdata/`, which were generated from the Python implementation; the command is
in `testdata/README.md`. Additional tests assert that every flag and every
near-miss reason is reachable from a fixture.
