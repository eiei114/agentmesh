# Issue evidence preflight parity fixtures

The expected files are generated from the vault's
`issue_evidence_preflight_common.py`. Each `<name>.input.json` is a stdio
request with an `op` field (`evaluate`, `extract_references`, `split_hints`,
`symbols`, `blocker_state`, `finalize_failure` or `format_comment`); the
generator calls the matching Python function and writes
`<name>.expected.json`. It never calls the Multica CLI, never reads a real
vault note and writes only these expectation files.

From the repository root:

```sh
python plugins/ops/issue-evidence-preflight/testdata/generate_expected.py
```

The generator imports `issue_evidence_preflight_common.py` (and its siblings
`autopilot_common.py`, `managed_projects_registry.py` and `repo_identity.py`)
from `~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`;
pass a path as the first argument to read it from elsewhere.

How each op is produced:

- `extract_references` -> `extract_evidence_repo_path_references(text)`, or
  `extract_repo_path_references(text)` for `"mode": "text"`.
- `symbols` -> `symbols_from_text(text)`, or `acceptance_symbols(text)` for
  `"mode": "acceptance"`.
- `split_hints` -> `categorize_split_hints`; `blocker_state` ->
  `blocker_state` with the supplied `status_by_id` and no Multica binary;
  `finalize_failure` -> `finalize_failure`; `format_comment` ->
  `format_preflight_comment`.
- `evaluate` -> `evaluate_issue_evidence` against a temporary synthetic
  workspace built from `evidence_facts`: a file for every `existing_paths`
  entry, a referrer file for every existing `.svelte` path that is not in
  `orphaned_paths`, and a successor file for every `rename_map` entry whose
  content satisfies the acceptance section exactly when `implements_acceptance`
  is true. `resolve_issue_source_text` is replaced by the request's `text` and
  `source`, and the temporary workspace path is mapped back to the request's
  synthetic `workspace_path`. A project with a `null` `workspace_path` is a
  `ManagedProject` with an empty path, which is what a remote repository
  resolves to.

The input files are hand-authored and committed; only the expected files are
regenerated. Inputs are synthetic: no real repository path, issue ID or secret
appears in them. Requests Python has no output for (metadata values whose
Python repr this port does not reproduce, impossible fact sets, mistyped
fields) have no fixture; `tests/parity.rs` covers them as `invalid_request`.

## Reused vault cases

| Vault test | Fixtures |
| --- | --- |
| `test_extracts_repo_paths_from_backticks` | `refs-python-backtick-extraction` |
| `test_preserves_leading_dot_in_hidden_paths` | `refs-python-leading-dot-preserved` |
| `test_skips_external_template_paths` | `refs-python-external-template-skipped` |
| `test_missing_repo_path_fails` | `eval-python-missing-repo-path` |
| `test_planned_new_file_reference_without_evidence_section_does_not_fail` | `eval-python-planned-file-without-evidence-section`, `refs-planned-file-without-evidence-section` |
| `test_existing_repo_path_passes` | `eval-python-existing-repo-path-passes` |
| `test_repo_required_issue_without_project_workspace_fails` | `eval-python-repo-required-without-workspace` |
| `test_portfolio_release_lane_does_not_require_a_single_repo_workspace` | `eval-python-portfolio-release-lane` |
| `test_plain_docs_issue_without_project_workspace_keeps_legacy_skip_reason` | `eval-python-docs-issue-keeps-legacy-skip-reason` |
| `test_npm_package_publish_target_does_not_require_repo_workspace` | `eval-python-npm-package-publish-target-needs-no-workspace` |
| `test_renamed_surface_detects_chatpanel_to_chatdrawer` | `eval-python-renamed-surface-chatpanel-to-chatdrawer` |
| `test_duplicate_already_implemented_after_blocker_done` | `eval-python-duplicate-after-blocker-done` |
| `test_blocked_but_valid_skips_preflight_failure` | `eval-python-blocked-but-valid` |
| `test_remote_only_managed_project_without_evidence_passes` | `eval-python-remote-only-project-without-evidence` |

`test_issue_signatures_scope_precedence.py` tests `issue_signatures` and
`infer_execution_lane_blocker` from `autopilot_common.py`, which this module
does not own and does not call; the `plugins/ops/managed-repair-scope` and
`plugins/ops/autopilot-common` crates carry those cases. This crate reads only
`metadata`, `parse_metadata_value` and `as_list` from `autopilot_common.py`,
and pins them through the `blocker-*` and `eval-metadata-*`/`eval-lane-*`
fixtures.

## Additional fixtures

- `refs-*`: frontmatter without a terminator, a `## Evidence` section followed
  by a shallower, blank-line or deeper heading, duplicate and
  punctuation-suffixed backticks, hidden `.foo` paths, URLs, wiki links and
  `mention://`, vault prefixes, `pi-extension-template/` prefixes, accepted
  and rejected suffixes and prefixes, backslash paths, unbalanced backticks.
- `hints-*`: every `categorize_split_hints` combination and the
  `scope-review` default; `symbols-*`: slash-less symbols, URLs, duplicates,
  casing and the acceptance mode.
- `blocker-*`: every `blocker_state` value, ids missing from the map, both
  metadata shapes (object and JSON string, with and without the
  `{"issue": ...}` envelope) and every `parse_metadata_value` branch
  (booleans, quoted strings, JSON arrays and objects, malformed JSON, blank
  strings, non-strings).
- `finalize-*`: every reason mapping with every blocker state, with and
  without `missing_paths` and `renamed_surfaces`.
- `comment-*`: the comment with and without the underlying reason, missing
  paths, renames and hints, and with absent or null fields.
- `eval-*`: every `evaluate_issue_evidence` branch end to end, the workspace
  availability matrix, project key inference, every workspace hint and
  boundary case, and every portfolio release lane trigger.
