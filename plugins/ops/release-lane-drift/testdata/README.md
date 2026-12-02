# Python parity fixtures

The requests are synthetic and cover `EvaluateTests`, `RegistryTests`,
`IssueBodyTests`, `DispatchEntrypointTests` and `SemverTests` from the vault's
`test_release_lane_drift.py`, plus `auto_release_trigger` and the three state
sets. Nothing here is a real registry row, issue, project id, owner or vault
path: the registry fragment and the workflow bodies are written for the test.

Every expected file is produced by the Python implementation, never written by
hand. From the repository root (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/release-lane-drift/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/release-lane-drift.py"
cargo test -p agentmesh-ops-release-lane-drift --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/release-lane-drift/testdata/generate_expected.py "$env:VAULT_SCRIPTS/release-lane-drift.py"
cargo test -p agentmesh-ops-release-lane-drift --test parity
```

The generator imports the module by path and rebuilds the call the request
names: `parse_semver`, `clean`, `cells`, `extract_github_repo`,
`parse_projects`, `workflow_triggers`, `auto_release_trigger`,
`dispatch_entrypoint`, `evaluate` and `build_issue_body`, plus `sorted()` of the
three state sets. It monkeypatches `read_workflow` the way the vault's own test
does, so the workflow text in a request is the only thing the Python gate sees;
nothing is fetched, dispatched or written.

`cargo test` needs no Python and no vault checkout: `check_parity` compares every
pair, and the extra tests assert that every `evaluate` state, every
`DRIFT_STATES` member and every dispatch note below is reachable from a fixture.

## Case map

- `evaluate` states: `evaluate-ahead-of-npm-tag-behind`,
  `evaluate-ahead-of-npm-no-tag`, `evaluate-ahead-of-npm-tag-ahead` (the
  `main > npm` branch with and without a newer tag),
  `evaluate-in-sync`, `evaluate-missing-tag` (`main == npm`, no tag),
  `evaluate-stale-tag`, `evaluate-tag-ahead`, `evaluate-npm-ahead`,
  `evaluate-no-release-workflow-missing`,
  `evaluate-no-release-workflow-none`, `evaluate-push-trigger`,
  `evaluate-push-trigger-in-list` (`push,workflow_dispatch`),
  `evaluate-not-dispatchable` (the collected note),
  `evaluate-not-dispatchable-default-note` (the default note),
  `evaluate-unpublished-package`, `evaluate-invalid-version`,
  `evaluate-unavailable` (the offline scan's error path).
- `parse_projects`: `parse-projects-registry` (separator row, a row without
  `project_key`, a `None` workspace, a GitHub URL workspace and a bare local
  path workspace, with the second registry section ignored),
  `parse-projects-duplicate-header` (a repeated header column keeps the last
  value, as Python's `dict(zip(header, row))` does, including a row dropped by
  an empty duplicate `project_key` and an empty duplicate `repo/workspace`),
  `parse-projects-no-projects-section`.
- `parse_semver`: `parse-semver-stable`, `parse-semver-leading-zero`,
  `parse-semver-prerelease`, `parse-semver-whitespace`, `parse-semver-empty`,
  `parse-semver-missing`.
- Cells: `clean-backticked`, `clean-plain`, `cells-pipe-row`.
- GitHub repo: `extract-github-repo-slug`, `extract-github-repo-https`,
  `extract-github-repo-dot-git`, `extract-github-repo-scp`,
  `extract-github-repo-local-path`, `extract-github-repo-backticked`.
- Triggers: `workflow-triggers-push-only`,
  `workflow-triggers-workflow-dispatch`,
  `workflow-triggers-before-permissions` (the `permissions:` cut),
  `workflow-triggers-sorted-unique`; `auto-release-trigger-missing`,
  `auto-release-trigger-none`, `auto-release-trigger-push`,
  `auto-release-trigger-workflow-dispatch`,
  `auto-release-trigger-push-and-dispatch`.
- Dispatch entrypoint: `dispatch-entrypoint-workflow-dispatch`,
  `dispatch-entrypoint-release-only`,
  `dispatch-entrypoint-workflow-run-gate` (quoted flow list),
  `dispatch-entrypoint-workflow-run-block-list` (YAML block list),
  `dispatch-entrypoint-workflow-run-no-name`,
  `dispatch-entrypoint-workflow-run-request-absent`,
  `dispatch-entrypoint-request-not-dispatchable`.
- Issue body: `build-issue-body-mixed` (ready ordered by state then key, two
  blocked rows ordered by key, one other row, and the `workflow_run` dispatch
  note), `build-issue-body-empty`, `build-issue-body-in-sync-and-unavailable`,
  `build-issue-body-unknown-versions` (Python's `None` in a ready row's `main`
  column and in the in-sync line, next to the `or "none"` columns).
- State sets: `state-sets`.
