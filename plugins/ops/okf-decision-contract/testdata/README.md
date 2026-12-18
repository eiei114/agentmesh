# OKF decision contract parity fixtures

The expected files are generated from the vault's `okf_decision_contract.py`.
Each `<name>.input.json` is a stdio request with an `op` field
(`normalize_decision_metadata`, `serves_default`, `_decision_status` or
`_string_tuple`); the generator calls the matching Python function directly and
writes `<name>.expected.json`. A `DecisionContractError` is written as the
kit's `{"error": {"kind": "failed", "message": ...}}` document. It never runs a
Multica command, never runs the vault's `mise` pin and writes only these
expectation files.

From the repository root:

```sh
python plugins/ops/okf-decision-contract/testdata/generate_expected.py
```

The generator imports `okf_decision_contract.py` from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
a path as the first argument to read it from elsewhere. Every input is a
synthetic request; no real issue id or vault path appears in them. The input
files are hand-authored and committed; only the expected files are regenerated.

## Reused vault cases

| Vault test | Fixture |
| --- | --- |
| `test_explicit_ai_decision_is_adopted_without_human_review` | `vault-explicit-ai-decision-adopted` |
| `test_inferred_decision_stays_candidate` | `vault-inferred-decision-stays-candidate` |
| `test_legacy_proposed_status_maps_to_candidate` | `vault-legacy-proposed-maps-to-candidate` |
| `test_unknown_explicit_decision_status_fails_closed` | `vault-unknown-explicit-status-fails-closed` |
| `test_source_refs_and_supersedes_accept_scalars_and_lists` | `vault-refs-scalar-and-list` |

## Additional fixtures

Fixture name prefixes group the branches: `status-*` (explicit canonical,
alias, tokenization, blank/null fallback, invalid with a hyphen), `legacy-status-*`
(every alias, unknown prose, missing, null), `helper-decision-status-*`,
`kind-*` (missing/null/blank/`none`/`null`, every kind, invalid),
`recorded-by-*` (every author, default, invalid, and its effect on the
`review_status`/`adoption_mode` defaults), `review-status-*`,
`adoption-mode-*` (blank/missing per record type, every explicit value,
invalid, candidate and adopted refusals, rejected/deferred/superseded with
`candidate` allowed), `impact-*`, `order-*` (which error wins when several
fields are invalid), `source_refs-*`/`supersedes-*` (absent, null, scalar,
blanks, duplicates, non-string scalars, dict items), `string-tuple-*` and
`serves-default-*`.
