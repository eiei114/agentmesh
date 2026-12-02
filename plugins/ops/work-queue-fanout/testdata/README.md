# Python parity fixtures

Every `*.input.json` is one stdio request and `*.expected.json` is what the
vault module answered for it. The requests and Multica-shaped payloads are
synthetic: no real issue, project, run, PR, path or secret appears in them.

From the repository root, set `VAULT_SCRIPTS` to the vault script directory and
regenerate the expected JSON with Python (Git Bash):

```bash
export VAULT_SCRIPTS="$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/work-queue-fanout/testdata/generate_expected.py \
  "$VAULT_SCRIPTS/work-queue-fanout.py"
cargo test -p agentmesh-ops-work-queue-fanout --test parity
```

In PowerShell:

```powershell
$env:VAULT_SCRIPTS = "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts"
python plugins/ops/work-queue-fanout/testdata/generate_expected.py "$env:VAULT_SCRIPTS/work-queue-fanout.py"
cargo test -p agentmesh-ops-work-queue-fanout --test parity
```

The generator imports the actual module and calls only the ported helpers:
`load_config`, `dependency_ready`, `conflicts`, `available_lane`,
`pick_candidates`, `job_key`, `job_scope`, `job_authorized` and
`local_guard_failure`. It patches the four seams the request carries instead of
a vault read: the parsed policy is written into a throwaway vault-shaped root so
`load_config`'s own decode and validation run; `dependency_ready` gets its
`fetch` from the request's `dependencies`; `available_lane` gets
`free_implementation_lanes.active_lanes` and `is_free_lane` patched to the
request's lane sets, with an assertion that those sets agree with what the
patched functions answer. Nothing else is read: no issue, journal, state file,
network or Multica CLI.

`cargo test` needs no Python and no vault checkout: `check_parity` compares every
pair, and the extra tests assert that every `op`, every policy reason, both roles,
every `job_key` and `job_scope` field, every forbidden flag and every local guard
reason is reachable from a fixture.

## Coverage

| Area | Cases |
| --- | --- |
| `load_config` | the valid policy, `schema_version` 2, `max_per_role` 4, both limits spelled as floats, `max_concurrent_tasks` 5 for `review` |
| `dependency_ready` | two satisfied ids, an unfinished dependency, a cancelled dependency, an empty `[]` text list, a text list with one id, a malformed object value, an unparsable `[` text, local refs without ids, ids plus local refs, an unreadable lookup, metadata carried as JSON text |
| `conflicts` | the same URL across projects, the same project with no URL on either side, the same project with two known URLs, two other projects |
| `available_lane` | the primary lane chosen before a free lane, the free lane when the primary is full, the mutable free slot excluded, a non-implementation lane's single default slot and its exhausted state, an implementation lane with no capacity entry |
| `pick_candidates` | the five-slot boundary, four active slots leaving one, active rows that do not consume a slot, the `review` role-limit override, a duplicate source across roles, a same-project/no-URL conflict, distinct PRs on one project, an unready row, eight review and eight blocked rows |
| `job_key` | the baseline, the same values in another key order, one case per scoped field, a row with only `role` |
| `job_scope` | a full issue, an issue with only `id` and `title` |
| `job_authorized` | the matching record, scope drift, an appended description, a member assignee, a drifted agent, `work_owner`, family and source drift, `pr_allowed`/`pr_required` true and `pr_allowed` as text, each of the ten forbidden flags, a forbidden flag spelled `TRUE`, a flag spelled `false` |
| `local_guard_failure` | each of the five local guard reasons, a `fanout_review_guard:` reason with an unknown and with an auth fragment, a review guard reason with no retryable fragment, a non-local reason |

A rejection is a decision: `load_config` answers
`{"error": {"kind": "failed", "message": "<python reason>"}}` and
`dependency_ready` answers `dependency_status_unavailable` for a lookup the
request does not carry, so the parity test compares those documents instead of a
`json.loads` exception.
