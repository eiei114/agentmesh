# Repository identity across GitHub renames

This crate ports `repo_identity.py`: the one Rust definition of repository
identity that the operations scripts share. GitHub keeps redirecting a renamed
repository's old name, so stored metadata, receipts, PR links and old clones
keep the old slug while new resources, clone paths and PR URLs use the current
one. Every comparison goes through here, and it only rewrites a slug the
registry names.

Ported:

- `RENAMED_REPOS` — old `owner/name` (lowercase) to current `owner/name`, one
  entry (`eiei114/agentmesh-private` → `eiei114/agentmesh`) that stays as long
  as GitHub keeps the redirect;
- `canonical_repo_slug` — the current slug for a renamed one, case-insensitive,
  otherwise the input unchanged;
- `canonical_github_url` — the rename rewrite inside an `https://github.com/`
  or `git@github.com:` URL, with the `.git` spelling, the path, a query, a
  fragment and a trailing newline kept verbatim, and every other host, scheme
  and unknown name returned unchanged;
- `equivalent_github_urls` — the input, its current name and each old name that
  redirects to it, returned sorted (Python's `sorted`, i.e. code point order);
- `same_repo` and `same_repo_url` — the two strict-comparison predicates.

The invariants the Python docstring names are kept: an owner allowlist, the
scheme/host check and the exactly-one-repository rule stay with the caller, and
nothing here loosens them. A slug outside the registry is never rewritten, so a
look-alike such as `eiei114/agentmesh-private-x` or `other/agentmesh-private`
can never compare equal to the renamed repository.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. `op` names the Python function; the remaining
fields are its arguments, and the response is that function's own return value,
so a shadow comparison against the Python module is a plain JSON comparison.

| `op` | Request fields | Result |
| --- | --- | --- |
| `canonical_repo_slug` | `slug` | the current slug, or `slug` unchanged |
| `canonical_github_url` | `url` | the canonical URL, or `url` unchanged |
| `equivalent_github_urls` | `url` | the sorted spelling list |
| `same_repo` | `a`, `b` | `true`/`false` |
| `same_repo_url` | `a`, `b` | `true`/`false` |
| `renamed_repos` | — | the registry as an object, old → current |

A non-string `slug`/`url` is returned unchanged, exactly as Python's
`isinstance(value, str)` guard does, so a stored `null` survives a
canonicalization pass instead of becoming `""`; `equivalent_github_urls` on a
non-string returns it alone. `same_repo` and `same_repo_url` keep Python's `==`
on the untouched values, so two `null`s are "the same".

A request that is not an object, a missing or non-string `op`, an unknown `op`,
and a missing argument all return
`{"error": {"kind": "invalid_request", "message": ...}}` with exit 2.

## Known boundaries

- Python's `IGNORECASE` folds a few non-ASCII letters onto the literal `i` and
  `s`; this crate matches the prefixes and the `.git` spelling
  ASCII-case-insensitively, so `.gİt` is not a `.git` suffix here. No real URL
  or slug carries those letters in that position.
- Python's `1 == 1.0` holds for two untouched numbers; `serde_json` keeps them
  distinct, so `same_repo` on the numbers `1` and `1.0` is `false` here. The
  guard exists for `None` and for strings, which both sides agree on.
- `renamed_repos` is answered from the registry, not by a Python function; its
  expected fixture is `dict(RENAMED_REPOS)`.

The Python authority, its importers and the cutover are out of scope: this
crate decides nothing about where a controller gets its identity from, and
`plugins/ops/managed-review-delivery` keeps its own copy of the two
`canonical_*` helpers until the owner records the dependency direction.

See [fixture regeneration](testdata/README.md) for the Python command behind
every expected file.
