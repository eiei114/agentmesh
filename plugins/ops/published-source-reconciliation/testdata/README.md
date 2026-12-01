# Python parity fixtures

The requests are synthetic and cover `ReconciliationTests` from the vault's
`test-published-source-reconciliation.py` plus every early return of
`guard_reason` and `ledger_reason`. No issue, PR, receipt, ledger or authority
file is read by the crate; each fixture states the facts the Python wrapper
would have taken from the filesystem.

Every expected file is produced by the Python implementation, never written by
hand. From the repository root (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/published-source-reconciliation/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/published-source-reconciliation.py"
cargo test -p agentmesh-ops-published-source-reconciliation --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/published-source-reconciliation/testdata/generate_expected.py "$env:VAULT_SCRIPTS/published-source-reconciliation.py"
cargo test -p agentmesh-ops-published-source-reconciliation --test parity
```

The generator imports the module by path, builds a temporary state directory per
case, writes the receipt, ledger and authority files, and calls the real
`guard_reason`, `ledger_reason`, `digest` and `all_merged`. Only these two
environment facts are substituted in the written fixtures: the temporary root
becomes `/srv/vault` and `socket.gethostname()` becomes `runner-a`, so no local
path or machine name is recorded. The readonly case patches `os.access`, as the
vault's own test does; the substitution and the patch do not change a verdict,
because Python compares the authority document against the same values.

`cargo test` needs no Python and no vault checkout: `check_parity` compares every
pair, and one test asserts that all seven `guard_reason` reasons and all seven
ledger reasons appear among the expected files.

## Case map

- Receipt: `valid-merged`, `receipt-unavailable`, `receipt-not-an-object`,
  `receipt-extra-key`, `receipt-missing-key`,
  `receipt-digest-ignores-key-order` (same verdict after key reordering),
  `receipt-digest-value-changed` (a value change fails the digest),
  `receipt-metadata-not-a-digest`, `receipt-metadata-missing`,
  `invalid-source-id`.
- Scope opt-in: `scope-merge-authorized`, `scope-review-only-disabled`,
  `scope-wave-missing`, `scope-stage-unknown`.
- Pull requests: `two-merged-prs`, `no-prs`, `draft-pr`, `closed-pr`,
  `pr-link-state-missing`, `pr-head-mismatch`, `pr-merge-commit-mismatch`,
  `pr-repo-node-mismatch`, `pr-publication-hold-head`.
- Quality: `quality-not-independently-reviewed`, `quality-blocking-reason`,
  `quality-approval-changes-requested`, `quality-approval-for-other-head`.
- Ledger: `ledger-unavailable`, `ledger-empty` (a zero-byte ledger is not
  continuity), `ledger-other-source`, `ledger-legitimate-append`,
  `ledger-conflict-on-done` (a `stage=done` row for this source with a different
  sha), `ledger-conflict-with-different-stage` (a `reviewed` row does not
  conflict), `ledger-review-then-conflicting-done`,
  `ledger-continuity-mismatch`, `ledger-prefix-not-a-line`,
  `ledger-prefix-beyond-data`, `ledger-prefix-hash-shape`,
  `ledger-authority-missing`, `ledger-authority-not-an-object`,
  `ledger-owner-host`, `ledger-owner-path`, `ledger-owner-continuity-flag`,
  `ledger-owner-schema`, `ledger-readonly`, `ledger-invalid-line`,
  `ledger-naive-timestamp`, `ledger-sha-shape`, `ledger-missing-issue`.
- Ledger row timestamp: `ledger-impossible-date` (February 30),
  `ledger-common-year-leap-day` (2025-02-29), `ledger-day-in-30-day-month`
  (2026-04-31) are invalid because `fromisoformat` is a `ValueError`;
  `ledger-leap-day-valid` (2024-02-29) and `ledger-uppercase-z-offset` pass;
  `ledger-lowercase-z-offset` is invalid, because Python only replaces the
  uppercase `Z`.
- Blank text: `receipt-approval-ref-control-blank` (`U+001C`/`U+001F` only, so
  `str.strip()` is empty and the receipt is a mismatch),
  `scope-control-padded-flag` (the same whitespace set lets
  `parse_metadata_value` read `\u001ctrue` as `True`).
- Helpers: `digest-key-order`, `digest-receipt`, `all-merged-empty`,
  `all-merged-open`, `all-merged-mixed`, and `ledger-operation-conflict` for the
  `ledger_reason` operation.
