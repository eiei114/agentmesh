# Issue evidence preflight

This crate ports the pure decisions of `issue_evidence_preflight_common.py`:
the check that stops an imported local issue from being dispatched when the
repository state its `## Evidence` section names no longer exists. Python
remains authoritative until a separate owner decision switches a controller.

Ported: the constants (`BACKTICK_RE`, `CODE_SUFFIXES`, `PATH_PREFIXES`,
`DONE_LIKE_STATUSES`, `ACCEPTANCE_MARKER`, `IMPLEMENTATION_MARKERS`,
`REPO_WORKSPACE_REQUIRED_HINTS`, `REPO_WORKSPACE_HINT_PATTERNS`,
`PROJECT_PREFIX_RE`, `EXTERNAL_TEMPLATE_PREFIXES`), `parse_metadata_value` and
`metadata` (from `autopilot_common.py`), `strip_frontmatter`, `extract_section`,
the evidence and acceptance extractors, `extract_repo_path_references`,
`categorize_split_hints`, `symbols_from_text`, `infer_project_key`,
`repo_workspace_hint_matches`, `requires_repo_workspace`,
`is_portfolio_release_lane`, `blocker_state`, `finalize_failure`,
`evaluate_issue_evidence` without the file system and
`format_preflight_comment`.

Not ported, and kept in the vault wrapper: `resolve_workspace_root`,
`resolve_issue_source_text`, `find_renamed_surface`, `is_text_like`,
`common_name_prefix`, `file_implements_acceptance`,
`is_orphaned_component_reference`, `checkout_dispatch_receipt` (so the
`dispatch` receipt branch), `apply_preflight_handoff`, `run_json`,
`fetch_issue_status` and every Multica CLI call. The crate reads no file or
environment variable, runs no process, reaches no network and uses no clock.

## Request shape

The binary reads one JSON object from stdin and writes one JSON result through
`agentmesh_ops_kit::run_stdio`. Every request has an `op` string. Field names
are Python's dict keys, so a shadow comparison is a plain JSON comparison.

| Operation | Request fields | Result |
| --- | --- | --- |
| `evaluate` | `issue`, `text`, `source`, `project`, `evidence_facts`, optional `status_by_id` | the `evaluate_issue_evidence` result object |
| `extract_references` | `text`, optional `mode` (`evidence`, the default, or `text`) | list of paths (`extract_evidence_repo_path_references` or `extract_repo_path_references`) |
| `split_hints` | `missing_paths` | list of hints |
| `symbols` | `text`, optional `mode` (`text`, the default, or `acceptance`) | list of symbols (`symbols_from_text` or `acceptance_symbols`) |
| `blocker_state` | `issue`, optional `status_by_id` | `no_blockers`, `blocked_local`, `blocked_unresolved` or `blockers_done` |
| `finalize_failure` | `result`, `reason_code`, `blocker`, optional `missing_paths`, `renamed_surfaces` | the updated result object |
| `format_comment` | `finding` | the comment text, ending in one newline |

`evaluate` takes what the wrapper resolved:

- `issue`: the issue JSON, with `metadata` in whatever shape the API returned
  (object, JSON string, `{"issue": ...}` envelope).
- `text` and `source`: `resolve_issue_source_text` output (the source label is
  `issue_description` or the local issue path).
- `project`: `null`, or `{"project_key", "workspace_path"}` where
  `workspace_path` is what `resolve_workspace_root` produced (`null` when there
  is no usable local workspace, for example a remote URL).
- `status_by_id`: issue id to status for the blockers. An id that is missing
  from the map counts as unresolved; the crate never fetches a status.
- `evidence_facts`: `workspace_exists` (required when `workspace_path` is set),
  `existing_paths` (referenced paths that exist), `orphaned_paths` (existing
  referenced `.svelte` files no other source file mentions) and `rename_map`
  (missing referenced path to `{"to", "implements_acceptance"}`, the successor
  `find_renamed_surface` found and whether `file_implements_acceptance` holds
  for it).

The decision order is Python's: unresolved blocker, portfolio release lane,
unavailable or missing workspace, no references, missing references (renamed,
duplicate or plainly missing), orphaned components, `references_exist`.
`blockers_done` turns `missing_repo_paths`, `orphaned_component_reference`,
`renamed_surface` and `duplicate_already_implemented` into
`stale_evidence_after_blocker_done` with `underlying_reason_code`.

A request that is not an object, an unknown `op`, a missing or mistyped field,
or an impossible fact set (`existing_paths` outside the referenced paths,
`orphaned_paths` outside `existing_paths`, a `rename_map` key that exists or is
not referenced, path facts for an unavailable workspace, `missing_paths`
outside `result.referenced_paths`, `renamed_surfaces` for a path not in
`missing_paths`) returns `{"error": {"kind": "invalid_request", ...}}`.

## Known differences

- A metadata value that Python would format with `str()` and that is a float,
  array or object (for example `blocked_by_issue_ids` containing a JSON
  object, or a `project_key` of `1.5`) is an `invalid_request` here, because
  its Python repr is not reproduced.
- `\b` after `pack`, `package.json`, `changelog.md` and `security.md` treats
  alphanumeric characters and `_` as word characters; for characters outside
  ASCII this follows Rust's `char::is_alphanumeric`, which can differ from
  Python's `\w` on combining marks.
- `Path(...).suffix` is reproduced for `/`-separated tokens. Tokens with a
  Windows drive prefix are not part of the fixtures.
