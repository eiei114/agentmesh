# Vault steward

This crate ports the decisions of the vault's `vault_steward.py`. The result
shaper (`build_result`) came first; this slice adds the guards the module was
still the only place for:

| Operation | Additional request fields | Result |
| --- | --- | --- |
| `build_result` (the default) | the steward result inputs | the shaped result |
| `normalize_repo_path` | `path` | path text with `/` separators |
| `validate_repo_path` | `root`, `path` | the posix spelling, or `kind: failed` |
| `push_deferred_reason` | `state`, optional `guard_hours`, `now` | the defer message or `null` |
| `validate_worktree_scope` | `scope` (string array or `null`) | `null`, or `kind: failed` |
| `list_conflicted_paths` | `porcelain_text` | the unmerged paths |
| `format_integrate_failure` | `detail`, `conflicted`, optional `rebase_aborted` | the message |

A request without `op` is `build_result`, which keeps the existing result
fixtures and every caller of the shaper unchanged.

Python stays authoritative. The caller performs the reads the Python functions
do themselves — resolving the vault root, reading `vault-push-state.json`,
running `git` — and passes the result in; nothing here reads the filesystem,
runs Git, writes the push state or contacts Multica, and the crate never
decides a push is allowed to happen. Every rejection message is the Python
`RuntimeError` text unchanged, sent as `kind: failed` (`{"error": {"kind",
"message"}}` on stdout, exit 1); a request that does not match the documented
shape is `kind: invalid_request` and exit 2.

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`.

## validate_repo_path

`root` is the caller's already-decided root — an absolute spelling such as
`/synthetic/vault`, never resolved here, because the module's own resolution
touches the filesystem. The rules are the Windows ones the steward applies on
the machine that owns the vault, on every host platform: a `..` part or a
drive-absolute, UNC or rooted-with-a-drive path is `unsafe vault path: <path>`,
and a path that would resolve outside `root` — a rooted path such as
`/abs.md`, or a drive-relative path such as `C:notes.md` whose drive is not the
root's — is `vault path escapes root: <path>`. Anything else is returned as
`Path(path).as_posix()`, so `./notes//note.md` becomes `notes/note.md` and an
empty path becomes `.`; `normalize_repo_path` is the narrower helper that only
replaces backslashes.

## push_deferred_reason

`state` is the already-read `vault-push-state.json` document (`{}` when the
file is missing or unreadable, exactly as the module's own reader falls back)
and `now` is the caller's instant as ISO-8601 text, so the decision is
deterministic: no `op` reads the clock.

The guard is checked first, as Python orders it: a `guard_hours` of zero or
less is no deferral and the state is never touched, and an omitted guard is
`VAULT_PUSH_GUARD_HOURS`'s default of 6. A missing, empty or unparseable
`last_push_iso` is also no deferral. Otherwise the age from the last push to
`now` is compared with the guard, a naive timestamp is read as UTC, and an age
inside the window is the exact Python message from the age in whole minutes and
the guard spelled like Python's `%g`:

```text
push deferred: last push 150m ago within 6h guard (VAULT_PUSH_GUARD_HOURS=6); commits local only
```

The crate must not create or update `vault-push-state.json`: the window is a
decision, never a write.

## validate_worktree_scope

An absent or empty scope is `an agent worktree requires exact --path
arguments`. An entry the vault helper excludes (the `.pi-subagents/` and
`.pi/tmp/` prefixes, the exact names such as `import_dry.json` or `progress.md`,
and the `.env`/`credentials.*` filename patterns, matched without case
sensitivity the way `fnmatch.fnmatch` does on Windows), one of `.multica/`,
`.pi/skills/`, `.opencode/skills/`,
`4_Project/Multica-Agent-Strategy/Data/feedback-events/`,
`.../Data/review-lessons/`, `.../Data/review-guardrail-evidence/`, or
`AGENTS.md`/`CLAUDE.md` itself is `worktree scope contains a runtime or
excluded path: <path>`. The rule is repeated in this crate rather than imported
from the crate that ports it, so this slice needs no dependency and no other
crate changes; the first offender in request order is the one reported, while
Python iterates a set and has no order to preserve.

## list_conflicted_paths and format_integrate_failure

Python asks Git for `--diff-filter=U`; the wrapper asks Git for status text
once and this reads the unmerged entries (`UU`, `AA`, `DD`, `AU`, `UA`, `DU`,
`UD`) out of it in the order Git printed them. Modified and untracked lines are
not conflicts, and a line too short to carry a path is ignored.

`conflicted` is the caller's conflict list, so the message never needs Git. Up
to twenty paths are named with ` (+N more)` beyond that, and `rebase_aborted`
chooses the aborted-rebase wording over the plain rebase wording. An empty list
renders `failed to integrate origin/main (keep both remote and local): <detail>`.

## Deliberate divergences

- An argument of the wrong type is `invalid_request` instead of Python's
  `TypeError`/`AttributeError`: a non-object `state`, a non-text
  `last_push_iso`, a non-array `scope` or `conflicted`, a `rebase_aborted` that
  is not a boolean, and a `now` that is not ISO-8601 while a timestamp is
  present. Python raises there, so there is nothing to compare against and the
  cases live in `tests/parity.rs`.
- `now` is a request field rather than the clock, and a naive `now` is read as
  UTC; Python's own `now` is always UTC-aware.
- Only the ISO-8601 spellings the fixtures use are parsed: `YYYY-MM-DD`,
  optionally `THH:MM[:SS[.ffffff]]`, optionally `Z`/`±HH:MM`/`±HHMM`/`±HH`.
  `datetime.fromisoformat` is otherwise more lenient.
- `format_integrate_failure` has no filesystem fallback: an absent `conflicted`
  is an empty list, where Python would ask Git for one.

## Tests

`tests/parity.rs` compares the library and the stdio binary with the fixtures in
`testdata/`, generated from the Python implementation; `testdata/README.md`
holds the command and the case map. Extra Rust tests cover the named Python
cases, the porcelain lines and the argument types Python cannot be handed.
