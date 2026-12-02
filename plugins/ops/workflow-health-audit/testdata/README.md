# Workflow-health audit parity fixtures

Expected JSON is generated from the authoritative vault Python implementation
and only synthetic documents. From this crate directory, regenerate with:

```powershell
python .\testdata\generate_expected.py "C:\Users\Keisu\Projects\Notes\obsidian-note\4_Project\Multica-Agent-Strategy\Scripts\audit-workflow-health.py"
```

```bash
python plugins/ops/workflow-health-audit/testdata/generate_expected.py \
  "$HOME/Projects/Notes/obsidian-note/4_Project/Multica-Agent-Strategy/Scripts/audit-workflow-health.py"
```

The generator imports that module (and the sibling modules it imports from the
vault's `Scripts/` directory) and calls the Python function named by each
request's `op`. Nothing else is read from the vault: every note text, log text
and `mtime`, issue row, managed project id and CI probe result is already in the
request, exactly as the Rust port receives it.

`cargo test` needs no Python and no vault checkout.

## Request shapes

| `op` | Python call | request fields |
| --- | --- | --- |
| `parse_dt` | `parse_dt(value)` | `value` (any JSON) |
| `parse_dataview_fields` | `parse_dataview_fields(path)` | `text` |
| `calendar_summary` | `calendar_summary(root, since)` | `since`, `files` (note name → text) |
| `collect_log_smells` | `collect_log_smells(root, since)` | `since`, `files` (label → `{mtime, text}`) |
| `issue_has_project_binding` | `issue_has_project_binding(issue)` | `issue` |
| `projectless_review_issues` | `projectless_review_issues(issues)` | `issues` |
| `review_scope_findings` | `review_scope_findings(issues, root, ci_probe=...)` | `issues`, `managed_ids`, `ci` (repo → `true`/`false`/`null`) |

Three calls read the filesystem in Python, so the generator lays the request
back out as files in one temporary directory per case:

- `parse_dataview_fields(path)` reads one `note.md` there.
- `calendar_summary(root, since)` globs `root / CALENDAR_DIR/*.md`. `CALENDAR_DIR`
  is a vault path and appears nowhere in the output, so the generator points the
  module constant at the case directory; the note file names stay synthetic.
- `collect_log_smells(root, since)` globs `root / PROGRESS_DIR/*.err` and stamps
  each finding with `str(path.relative_to(root))`. That label is a vault path in
  production, so the generator points `PROGRESS_DIR` at the case directory: the
  label is then the bare file name, which is what the request's key carries. A
  real wrapper passes the root-relative path it globbed. `os.utime` sets each
  file's `mtime` from the request, so the `since` window is exercised without
  depending on when the fixtures were written. A file whose `mtime` the wrapper
  cannot read is simply not supplied, which is Python's `OSError` skip.

`review_scope_findings` loads the managed-project registry itself. The generator
installs a stub `managed_projects_registry` module whose `load_managed_projects`
returns the request's `managed_ids` — the same slice the port takes as an input,
so no registry file is read and no project id leaves the request.

The CI probe is a request field too. Python's `github_workflow_exists()` reports
`False` for a repository with no `workflows` directory (a `404`, or a zero
`length`), `True` for a repository whose inventory `gh` could not read — an
unreadable inventory is never a finding — and `True` for a repository with
workflows. `ci` therefore maps a repository to `true`/`false`, and a `null` or
missing entry stands for the unreadable inventory, which is why it produces no
finding.

`review_scope_findings()` hard-codes the `eiei114/` owner prefix in its
`re.finditer` pattern, so the fixtures keep that prefix and every repository
name after it is synthetic (`example-repo`, `aaa-repo`, ...). No real
repository, project id, issue identifier or vault path appears in a fixture;
`tests/parity.rs` scans for them.

## Projections

- Datetimes cannot be JSON: a `datetime` becomes `isoformat()`, which is the
  shape the port returns. `parse_dt()` normalizes to UTC, so every expected
  timestamp ends in `+00:00`.
- Every timestamp in the fixtures carries an explicit offset. `parse_dt()` reads
  a timestamp without one in the process local time zone, as Python's
  `astimezone()` does, so a naive fixture value would pin the machine that
  generated it.
- `collect_log_smells` walks `glob("*.err")`, whose order the filesystem
  decides. The generator sorts its findings by `path`, which is the order the
  port reports.
- A counter becomes a JSON object, so `status_counts` and `skip_reason_counts`
  compare as maps and key order does not matter.

## Case map

- `parse_dt`: `parse-dt-zulu`, `parse-dt-offset`, `parse-dt-negative-offset`,
  `parse-dt-fraction`, `parse-dt-offset-seconds`,
  `parse-dt-microsecond-truncation`, `parse-dt-empty`, `parse-dt-null`,
  `parse-dt-invalid-hour`, `parse-dt-non-string` (a value `parse_dt` cannot call
  `.replace()` on reads as unreadable, not as an error).
- `parse_dataview_fields`: `dataview-fields-basic` (a blank value, a line with no
  `::`, a bullet whose `- ` is part of the field name, a space inside the
  field name), `dataview-fields-bom`, `dataview-fields-unicode-space`,
  `dataview-fields-line-boundaries` (`\r\n`, `\r`, `U+2028`, `U+2029`, `U+0085`,
  `\v`, `\f`, `\x1c`, `\x1d`, `\x1e`), `dataview-fields-duplicate-key`,
  `dataview-fields-no-fields`, `dataview-fields-empty-text`.
- `calendar_summary`: `calendar-summary-mixed` (a note before the window is
  skipped, one without `scheduled_at` and one with an unreadable one are
  counted), `calendar-summary-empty`, `calendar-summary-boundary` (exactly
  `since` is inside the window, one second earlier is not),
  `calendar-summary-empty-values` (an empty `ai_status` is falsy and not
  counted), `calendar-summary-skip-reason-only`.
- `collect_log_smells`: `log-smells-both-phrases`,
  `log-smells-window-boundary` (exactly `since` is inside),
  `log-smells-older-than-window`, `log-smells-one-phrase`,
  `log-smells-empty-files`,
  `log-smells-no-matching` (`unknown assignee`), `log-smells-empty-quotes`
  (an empty quoted name falls through to the next `matching "`),
  `log-smells-multiline-detail`, `log-smells-two-files`.
- `issue_has_project_binding`: `binding-nested-project`, `binding-project-id`,
  `binding-legacy-project-id`, `binding-metadata-project-id`,
  `binding-metadata-project-key`, `binding-metadata-packed`,
  `binding-nested-project-not-a-dict`, `binding-nested-project-zero-id`,
  `binding-wrapped-issue` (only `metadata()` unwraps an `issue` wrapper),
  `binding-falsy-shapes`, `binding-none`.
- `projectless_review_issues`: `projectless-open-todo`, `projectless-done`,
  `projectless-bound`, `projectless-case-insensitive`,
  `projectless-other-title`, `projectless-metadata-binding`,
  `projectless-every-live-status`, `projectless-empty-list`.
- `review_scope_findings`: `review-scope-outside-once-per-project` (two issues in
  one unmanaged project are named once, by the first identifier, and a `done`
  issue in another is not reported), `review-scope-human-owned-skipped`,
  `review-scope-human-and-ai`, `review-scope-ci-free`,
  `review-scope-two-ci-free-repos`, `review-scope-ci-present`,
  `review-scope-ci-unknown`, `review-scope-ci-not-probed`,
  `review-scope-repo-lowercased`, `review-scope-both-findings`,
  `review-scope-no-pr-url`, `review-scope-done-pr-url-not-probed`,
  `review-scope-foreign-org-ignored`, `review-scope-nested-project-ignored`
  (only `project_id` counts, not the nested `project` object),
  `review-scope-id-fallback`.
