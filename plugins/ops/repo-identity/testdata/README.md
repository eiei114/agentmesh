# Python parity fixtures

From the agentmesh repository root, set `VAULT_ROOT` to the vault checkout root
and run in Bash (or run the command on its own line in PowerShell):

```bash
python plugins/ops/repo-identity/testdata/regenerate.py \
  "$VAULT_ROOT/4_Project/Multica-Agent-Strategy/Scripts/repo_identity.py"
cargo test -p agentmesh-ops-repo-identity --test parity
```

The generator imports `repo_identity.py` by path with `importlib`, so no
controller, PR heal, review delivery or Multica call runs. Every expected file
is one of:

- `canonical_repo_slug(...)`, `canonical_github_url(...)`,
  `same_repo(...)`, `same_repo_url(...)` or `equivalent_github_urls(...)`'
  own return value for the matching request;
- `dict(RENAMED_REPOS)` for `renamed-repos` — the registry op has no Python
  function of its own.

Inputs are synthetic: the renamed slug pair the registry already holds, `pull/nn`
path segments, and a `?diff=split#file-x` suffix. No real PR number, issue id,
agent name or vault path appears in a fixture, and `tests/parity.rs` asserts
that (`fixtures_are_synthetic`).

## Cases reused from `test_repo_identity.py`

| Python test | Cases here |
| --- | --- |
| `test_slug` | `slug-renames-old`, `slug-current-unchanged`, `slug-uppercase-old`, `slug-other-repo-unchanged`, `slug-prefixed-name-unchanged`, `slug-other-owner-unchanged` |
| `test_https_forms` | `https-bare`, `https-dot-git`, `https-trailing-slash`, `https-current-unchanged` |
| `test_pr_paths` | `https-pr-path`, `https-pr-files-fragment` |
| `test_ssh` | `ssh-bare`, `ssh-dot-git` |
| `test_case` | `https-uppercase-path` |
| `test_unknown_unchanged` | `url-other-repo-unchanged`, `url-prefixed-name-unchanged`, `url-foreign-host-unchanged`, `url-http-scheme-unchanged`, `url-empty-unchanged`, `url-not-a-url-unchanged`, `url-null-unchanged` |
| `test_same` | `same-repo-renamed-pair`, `same-repo-other-repo`, `same-repo-url-pull-path`, `same-repo-url-other-repo`, `same-repo-url-other-number` |
| `test_equivalent_urls` | `equivalent-urls-current`, `equivalent-urls-old`, `equivalent-urls-other-repo`, `equivalent-urls-mixed-case` |

Each Python test is also ported as a Rust test of the same name in
`tests/parity.rs`, so the pinned strings are readable without opening a fixture.

## Synthetic cases the Python tests imply but do not cover

- `slug-null-unchanged`, `slug-number-unchanged`, `url-number-unchanged`: the
  `isinstance(value, str)` guard — a `None` or a number is returned unchanged
  instead of raising.
- `url-query-and-fragment`: `?diff=split#file-x` stays in the remainder.
- `url-bare-issues-remainder`: an old-name URL whose remainder is a bare
  `/issues`; the name ends at the separator, so the rewrite happens.
- `url-uppercase-dot-git`: `IGNORECASE` covers the `.git` group, so `.GIT` is a
  suffix and is kept as written.
- `url-trailing-newline`: Python's `$` ends the name before a final newline, so
  a URL read from a file without stripping still canonicalizes.
- `equivalent-urls-mixed-case`: an uppercase input, where the sorted three-member
  list (`E` before `e`, `-` before `/`) differs from insertion order.
- `equivalent-urls-non-string`: a non-string returns itself alone.
- `same-repo-null-pair`: two `None`s are the same value under Python's `==`.
- `renamed-repos`: the registry itself.

## Also pinned in `tests/parity.rs`

`managed_review_delivery_urls_stay_identical` repeats every URL of the
`managed-review-delivery` `repo_identity` unit tests, so this crate's
`canonical_github_url` output is the same for each of them, and checks that a
canonical URL is a fixed point.
