# Intake gate parity fixtures

The expected files are generated from the vault's `intake-gate.py`. Each
`<name>.input.json` is a stdio request with an `op` field. The generator runs the
real `IntakeGate` (or the module helper the op names) with fake `api` and `gh`
callables that replay the request's scripted reads and trigger write outcomes,
and writes `<name>.expected.json`: the Python result, final state, final
triggers and the ordered call list. It never runs a Multica or GitHub command and
never reads or writes the vault's state or `Registry/intake-gate.json`.

From the repository root:

```sh
python plugins/ops/intake-gate/testdata/generate_expected.py
```

The generator imports `intake-gate.py` (and its `pi_maintenance.py`) from
`~/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/`; pass
the path of `intake-gate.py` as the first argument to read it from elsewhere.

The inputs are synthetic and committed. `--write-inputs` rebuilds them from the
scenarios in `generate_expected.py` (a few chain the Python output of a first
pass into the second request) before generating the expected files:

```sh
python plugins/ops/intake-gate/testdata/generate_expected.py --write-inputs
```

All names, project ids and repositories are made up; no real issue id, token,
credential or live URL appears.

## Cases

The 14 cases of the vault's `test_intake_gate.py`:

| Vault test | Fixture |
| --- | --- |
| empty project disables only its enabled schedule triggers | `run-empty-project-disables-only-enabled-schedule-triggers` |
| member-assigned backlog does not open | `run-member-assigned-backlog-does-not-open` |
| open dependency PR keeps an OSS project open | `run-open-dependency-pr-keeps-oss-project-open` |
| weekly-lane projects ignore dependency PRs but not backlog | `run-weekly-lane-ignores-dependency-prs-but-not-backlog` |
| reopened project gets back exactly the triggers the gate took | `run-reopened-project-gets-back-exactly-the-gated-triggers` |
| steady state makes no writes | `run-steady-state-makes-no-writes` |
| dry-run writes nothing | `run-dry-run-writes-nothing` |
| unreadable backlog reopens everything and closes nothing | `run-unreadable-backlog-reopens-everything-and-closes-nothing` |
| GitHub failure opens repo projects but still gates ops by backlog | `run-github-failure-opens-repo-projects-but-gates-ops-by-backlog` |
| unreadable autopilot list changes nothing | `run-unreadable-autopilot-list-changes-nothing` |
| disabled policy releases everything | `run-disabled-policy-releases-everything` |
| paused or renamed intake gets triggers back | `run-paused-intake-gets-its-triggers-back`, `run-renamed-intake-gets-its-triggers-back` |
| failed disable is remembered | `run-failed-disable-is-remembered` |
| repo URL normalization | `repo_name-*` |

Added cases:

- `rows-*`, `filter_intakes-*`: list unwrapping and title-prefix / project filtering.
- `backlog_projects-*`: one to three pages, a read error on a later page, an empty
  page that claims more, member-assigned and project-less issues.
- `project_repos-*`: no cache, fresh, expired, exactly at the TTL, other timezone,
  invalid, naive, partial and non-object cache entries, short, fractional and
  zero TTL, and a failed read.
- `dependency_repos-*`: several owners and authors, a failed search (first and
  later), malformed entries and non-list payloads.
- `why_open-*`: every reason and the check order, including the weekly-lane
  exception before the repo check.
- `run-*`: title sorting, duplicate ids, shared projects, repo cache use in a
  pass, trigger kind and enabled filtering, gated autopilots missing from the
  list, release edge cases (deleted, already enabled, budget exhaustion, partial
  release, update/read-back errors, read-back mismatch, schedule drift and
  restore failure), close edge cases (budget, update error, read-back errors,
  listing failures) and the 200-character error cut.
