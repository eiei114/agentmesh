# Python parity fixtures

The requests are synthetic. They carry placeholder SHAs (`1111111`, `2222222`,
`3333333`), a placeholder root (`/synthetic/vault`), example.test co-author text
and invented paths, never a vault path, a real SHA or a secret.

Every expected file is produced by the Python implementation, never written by
hand. The generator imports the vault's `vault-split-commit.py` and
`vault_persist_hook.py`, replaces `resolve_vault_root`, `run_steward` and
`audit_vault_stale_diff` with recorders, and then runs the real `main()` (or
`persist_vault_changes`) once per request, so the fixtures hold what Python
actually projects, prints and returns. Nothing touches the vault.

From the repository root (Git Bash), with the vault checkout at its usual path:

```bash
python plugins/ops/vault-split-commit/testdata/generate_expected.py
```

If the vault checkout is elsewhere, point `VAULT_SCRIPTS` at the directory that
holds `vault-split-commit.py`:

```bash
VAULT_SCRIPTS="/path/to/your/vault/4_Project/Multica-Agent-Strategy/Scripts" \
  python plugins/ops/vault-split-commit/testdata/generate_expected.py
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "C:/Users/Keisu/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/vault-split-commit/testdata/generate_expected.py
```

Then compare with the port:

```bash
cargo test -p agentmesh-ops-vault-split-commit --test parity
```

`cargo test` needs no Python and no vault checkout.

## Case map

- `plan_invocation`: `plan-invocation-all-flags` (every flag at once, `--path`
  repeated with the same value, `--no-feedback`), `plan-invocation-apply`,
  `plan-invocation-apply-no-feedback`, `plan-invocation-dry-run`,
  `plan-invocation-root-blank` (`--root ""`), `plan-invocation-root-whitespace`
  (`--root "   "`), `plan-invocation-root-trimmed`, `plan-invocation-equals-form`
  (`--flag=value`), `plan-invocation-no-mode` (the missing-mode error and exit
  2), `plan-invocation-audit-stale` and `plan-invocation-audit-with-apply`
  (`--audit-stale` returns before the steward call, so the projection is `null`).
- `exit_code`: `exit-code-error`, `exit-code-bucket-count`,
  `exit-code-refusing-non-main`, `exit-code-clean` and the two near misses
  `exit-code-near-miss-bucket-count` (`bucket_count differs`) and
  `exit-code-near-miss-refusing` (`refusing to run on a dev branch`).
- `render_text`: `render-text-applied` (buckets, excluded, commits with SHAs,
  pushed), `render-text-dry-run` (no SHA, so `(dry-run)`), `render-text-error`
  (the stderr line), `render-text-empty-excluded`, `render-text-null-keys`
  (missing keys and `null` render like empty), `render-text-push-deferred` and
  `render-text-skipped`.
- `render_audit_text` / `audit_exit_code`: `render-audit-text-stale`,
  `render-audit-text-clean`, `render-audit-text-empty-stale-paths`,
  `audit-exit-code-stale`, `audit-exit-code-clean` and
  `audit-exit-code-missing-stale` (a payload without a `stale` key, which
  Python's `.get` treats as false).
- `persist_request`: `persist-request-not-applied` (`null`),
  `persist-request-defaults`, `persist-request-explicit`,
  `persist-request-root-null` and `persist-request-root-blank`.
