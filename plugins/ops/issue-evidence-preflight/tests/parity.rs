use std::path::Path;

use agentmesh_ops_issue_evidence_preflight::{
    handle, ACCEPTANCE_MARKER, CODE_SUFFIXES, DONE_LIKE_STATUSES, EXTERNAL_TEMPLATE_PREFIXES,
    IMPLEMENTATION_MARKERS, PATH_PREFIXES, REPO_WORKSPACE_HINT_PATTERNS,
    REPO_WORKSPACE_REQUIRED_HINTS,
};
use serde_json::{json, Value};

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load")
}

fn of_op(op: &str) -> Vec<agentmesh_ops_kit::ParityCase> {
    cases()
        .into_iter()
        .filter(|case| case.input["op"] == op)
        .collect()
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("issue-evidence-preflight cases should match Python output");
    assert!(count >= 400, "expected the full fixture set, got {count}");
}

#[test]
fn constants_are_the_python_constants() {
    assert_eq!(CODE_SUFFIXES.len(), 17);
    assert_eq!(CODE_SUFFIXES[0], ".ts");
    assert_eq!(CODE_SUFFIXES[16], ".toml");
    assert_eq!(PATH_PREFIXES.len(), 9);
    assert_eq!(PATH_PREFIXES[1], "src-tauri/");
    assert_eq!(
        DONE_LIKE_STATUSES,
        ["done", "completed", "cancelled", "canceled", "closed"]
    );
    assert_eq!(ACCEPTANCE_MARKER, "## Acceptance criteria");
    assert_eq!(IMPLEMENTATION_MARKERS.len(), 5);
    assert_eq!(REPO_WORKSPACE_REQUIRED_HINTS.len(), 10);
    assert_eq!(REPO_WORKSPACE_REQUIRED_HINTS[4], "リポジトリメタデータ");
    assert_eq!(REPO_WORKSPACE_HINT_PATTERNS.len(), 4);
    assert_eq!(
        EXTERNAL_TEMPLATE_PREFIXES,
        ["pi-extension-template/", "pi-extension-template@"]
    );
}

#[test]
fn fixtures_cover_every_reason_code() {
    let evaluations = of_op("evaluate");
    for reason in [
        "blocked_but_valid",
        "portfolio_release_lane",
        "no_repo_references",
        "repo_workspace_unavailable",
        "repo_workspace_missing",
        "workspace_unavailable",
        "workspace_missing",
        "duplicate_already_implemented",
        "renamed_surface",
        "missing_repo_paths",
        "orphaned_component_reference",
        "references_exist",
        "stale_evidence_after_blocker_done",
    ] {
        assert!(
            evaluations
                .iter()
                .any(|case| case.expected["reason_code"] == reason),
            "no evaluate fixture for {reason}"
        );
    }
    for underlying in [
        "missing_repo_paths",
        "orphaned_component_reference",
        "renamed_surface",
        "duplicate_already_implemented",
    ] {
        assert!(
            evaluations.iter().any(|case| {
                case.expected["reason_code"] == "stale_evidence_after_blocker_done"
                    && case.expected["underlying_reason_code"] == underlying
                    && case.expected["blocker_state"] == "blockers_done"
            }),
            "no blocker-done fixture for {underlying}"
        );
    }
    for blocker in [
        "no_blockers",
        "blocked_local",
        "blocked_unresolved",
        "blockers_done",
    ] {
        assert!(
            of_op("blocker_state")
                .iter()
                .any(|case| case.expected == blocker),
            "no blocker_state fixture for {blocker}"
        );
    }
}

#[test]
fn fixtures_cover_the_finalize_mapping_and_every_split_hint() {
    let finalized = of_op("finalize_failure");
    for reason in [
        "missing_repo_paths",
        "orphaned_component_reference",
        "renamed_surface",
        "duplicate_already_implemented",
    ] {
        assert!(finalized.iter().any(|case| {
            case.input["reason_code"] == reason
                && case.input["blocker"] == "blockers_done"
                && case.expected["reason_code"] == "stale_evidence_after_blocker_done"
                && case.expected["underlying_reason_code"] == reason
        }));
        assert!(finalized.iter().any(|case| {
            case.input["reason_code"] == reason
                && case.input["blocker"] != "blockers_done"
                && case.expected["reason_code"] == reason
                && case.expected.get("underlying_reason_code").is_none()
        }));
    }
    assert!(finalized
        .iter()
        .any(|case| case.input.get("missing_paths").is_none()
            && case.expected.get("split_hints") == case.input["result"].get("split_hints")));
    let hints = of_op("split_hints");
    for hint in [
        "ui/rendering",
        "protocol/backend",
        "command/state integration",
        "scope-review",
    ] {
        assert!(
            hints
                .iter()
                .any(|case| case.expected.as_array().unwrap().contains(&json!(hint))),
            "no split hint fixture for {hint}"
        );
    }
}

#[test]
fn fixtures_pin_the_comment_layout() {
    let comments = of_op("format_comment");
    let exact = |name: &str| -> String {
        comments
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("missing fixture {name}"))
            .expected
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        exact("comment-with-everything"),
        "Issue Evidence Preflight failed.\n\
         \n\
         - reason: `duplicate_already_implemented`\n\
         - blocker_state: `blockers_done`\n\
         - source: `issue_description`\n\
         - dispatch_reason: `stale_evidence_after_blocker_done`\n\
         - missing_paths:\n  - `a/x.svelte`\n  - `a/y.ts`\n\
         - renamed_surfaces:\n  - `a/x.svelte` -> `a/x2.svelte`\n  - `a/y.ts` -> `a/y2.ts`\n\
         - split_hints: ui/rendering, command/state integration\n\
         \n\
         Do not start this issue until the evidence is refreshed against the current repo state.\n"
    );
    assert_eq!(
        exact("comment-minimal"),
        "Issue Evidence Preflight failed.\n\
         \n\
         - reason: `workspace_unavailable`\n\
         - blocker_state: `no_blockers`\n\
         - source: `issue_description`\n\
         \n\
         Do not start this issue until the evidence is refreshed against the current repo state.\n"
    );
    for case in &comments {
        let text = case.expected.as_str().unwrap();
        assert!(
            text.ends_with(".\n") && !text.ends_with("\n\n"),
            "{}",
            case.name
        );
    }
}

#[test]
fn fixtures_exercise_every_workspace_hint() {
    let evaluations = of_op("evaluate");
    for hint in REPO_WORKSPACE_REQUIRED_HINTS {
        let hit = evaluations.iter().any(|case| {
            let haystack = format!(
                "{} {}",
                case.input["text"].as_str().unwrap_or(""),
                case.input["issue"]["title"].as_str().unwrap_or("")
            )
            .to_lowercase();
            haystack.contains(hint) && case.expected["requires_repo_workspace"] == true
        });
        assert!(hit, "no fixture requires a workspace through {hint:?}");
    }
}

#[test]
fn the_wrapper_facts_decide_the_filesystem_branches() {
    let request = |existing: Value, rename: Value, orphaned: Value| {
        json!({
            "op": "evaluate",
            "issue": { "description": "", "metadata": { "project_key": "demo" } },
            "text": "## Evidence\n`src/a.svelte` `src/b.ts`",
            "source": "issue_description",
            "project": { "project_key": "demo", "workspace_path": "ws" },
            "evidence_facts": {
                "workspace_exists": true,
                "existing_paths": existing,
                "orphaned_paths": orphaned,
                "rename_map": rename,
            },
        })
    };
    let reason = |request: Value| handle(request).unwrap()["reason_code"].clone();
    let both = json!(["src/a.svelte", "src/b.ts"]);
    assert_eq!(
        reason(request(both.clone(), json!({}), json!([]))),
        "references_exist"
    );
    assert_eq!(
        reason(request(both, json!({}), json!(["src/a.svelte"]))),
        "orphaned_component_reference"
    );
    assert_eq!(
        reason(request(json!(["src/b.ts"]), json!({}), json!([]))),
        "missing_repo_paths"
    );
    let rename =
        json!({ "src/a.svelte": { "to": "src/c.svelte", "implements_acceptance": false } });
    assert_eq!(
        reason(request(json!(["src/b.ts"]), rename, json!([]))),
        "renamed_surface"
    );
    let implemented =
        json!({ "src/a.svelte": { "to": "src/c.svelte", "implements_acceptance": true } });
    assert_eq!(
        reason(request(json!(["src/b.ts"]), implemented, json!([]))),
        "duplicate_already_implemented"
    );
}

#[test]
fn the_result_never_touches_the_request_text() {
    let result = handle(json!({
        "op": "evaluate",
        "issue": { "metadata": {} },
        "text": "SECRET-ISSUE-TEXT without references",
        "source": "issue_description",
        "project": { "project_key": "demo", "workspace_path": null },
        "evidence_facts": {},
    }))
    .unwrap();
    assert!(!result.to_string().contains("SECRET-ISSUE-TEXT"));
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let evaluate = |patch: Value| {
        let mut request = json!({
            "op": "evaluate",
            "issue": { "title": "t", "metadata": {} },
            "text": "## Evidence\n`src/a.ts`",
            "source": "issue_description",
            "project": { "project_key": "demo", "workspace_path": "ws" },
            "evidence_facts": { "workspace_exists": true, "existing_paths": [] },
        });
        for (key, value) in patch.as_object().unwrap() {
            if value.is_null() && key.starts_with('-') {
                request.as_object_mut().unwrap().remove(&key[1..]);
            } else {
                request[key] = value.clone();
            }
        }
        request
    };
    let finalize = |patch: Value| {
        let mut request = json!({
            "op": "finalize_failure",
            "result": { "referenced_paths": ["a/b.ts"] },
            "reason_code": "missing_repo_paths",
            "blocker": "no_blockers",
            "missing_paths": ["a/b.ts"],
        });
        for (key, value) in patch.as_object().unwrap() {
            request[key] = value.clone();
        }
        request
    };
    for request in [
        Value::Null,
        json!([]),
        json!("evaluate"),
        json!({}),
        json!({ "op": 1 }),
        json!({ "op": "unknown" }),
        json!({ "op": "evaluate" }),
        json!({ "op": "extract_references" }),
        json!({ "op": "extract_references", "text": 1 }),
        json!({ "op": "extract_references", "text": "x", "mode": "nope" }),
        json!({ "op": "extract_references", "text": "x", "mode": 1 }),
        json!({ "op": "symbols" }),
        json!({ "op": "symbols", "text": "x", "mode": "nope" }),
        json!({ "op": "split_hints" }),
        json!({ "op": "split_hints", "missing_paths": "a" }),
        json!({ "op": "split_hints", "missing_paths": [1] }),
        json!({ "op": "blocker_state" }),
        json!({ "op": "blocker_state", "issue": [] }),
        json!({ "op": "blocker_state", "issue": {}, "status_by_id": [] }),
        json!({ "op": "blocker_state", "issue": {}, "status_by_id": { "a": 1 } }),
        // A metadata value whose Python repr this port does not reproduce.
        json!({ "op": "blocker_state", "issue": { "metadata": { "blocked_by_issue_ids": "{\"a\": 1}" } } }),
        json!({ "op": "blocker_state", "issue": { "metadata": { "blocked_by_issue_ids": [[1]] } } }),
        json!({ "op": "blocker_state", "issue": { "metadata": { "blocked_by_issue_ids": [1.5] } } }),
        json!({ "op": "format_comment" }),
        json!({ "op": "format_comment", "finding": [] }),
        json!({ "op": "format_comment", "finding": { "reason_code": 1 } }),
        json!({ "op": "format_comment", "finding": { "missing_paths": "a" } }),
        json!({ "op": "format_comment", "finding": { "missing_paths": [1] } }),
        json!({ "op": "format_comment", "finding": { "split_hints": [null] } }),
        json!({ "op": "format_comment", "finding": { "renamed_surfaces": "a" } }),
        json!({ "op": "format_comment", "finding": { "renamed_surfaces": ["a"] } }),
        json!({ "op": "format_comment", "finding": { "renamed_surfaces": [{ "from": 1 }] } }),
        json!({ "op": "format_comment", "finding": { "underlying_reason_code": 7 } }),
        json!({ "op": "finalize_failure" }),
        finalize(json!({ "result": [] })),
        finalize(json!({ "reason_code": 1 })),
        finalize(json!({ "blocker": null })),
        finalize(json!({ "missing_paths": "a" })),
        finalize(json!({ "missing_paths": [1] })),
        // missing_paths without referenced_paths, or outside them.
        finalize(json!({ "result": {} })),
        finalize(json!({ "result": { "referenced_paths": "a/b.ts" } })),
        finalize(json!({ "result": { "referenced_paths": ["other/c.ts"] } })),
        finalize(json!({ "renamed_surfaces": "a" })),
        finalize(json!({ "renamed_surfaces": ["a"] })),
        finalize(json!({ "renamed_surfaces": [{ "from": "a/b.ts" }] })),
        finalize(json!({ "renamed_surfaces": [{ "from": "x/y.ts", "to": "x/z.ts" }] })),
        finalize(
            json!({ "missing_paths": null, "renamed_surfaces": [{ "from": "a/b.ts", "to": "a/c.ts" }] }),
        ),
        evaluate(json!({ "-issue": null })),
        evaluate(json!({ "issue": [] })),
        evaluate(json!({ "issue": { "title": 5 } })),
        evaluate(json!({ "-text": null })),
        evaluate(json!({ "text": 5 })),
        evaluate(json!({ "-source": null })),
        evaluate(json!({ "source": null })),
        evaluate(json!({ "-project": null })),
        evaluate(json!({ "project": "demo" })),
        evaluate(json!({ "project": {} })),
        evaluate(json!({ "project": { "project_key": 1, "workspace_path": null } })),
        evaluate(json!({ "project": { "project_key": "demo" } })),
        evaluate(json!({ "project": { "project_key": "demo", "workspace_path": 3 } })),
        evaluate(json!({ "-evidence_facts": null })),
        evaluate(json!({ "evidence_facts": [] })),
        evaluate(json!({ "status_by_id": [] })),
        evaluate(json!({ "status_by_id": { "a": 1 } })),
        evaluate(json!({ "evidence_facts": { "workspace_exists": "yes" } })),
        evaluate(json!({ "evidence_facts": { "existing_paths": "src/a.ts" } })),
        evaluate(json!({ "evidence_facts": { "workspace_exists": true, "orphaned_paths": [1] } })),
        evaluate(json!({ "evidence_facts": { "workspace_exists": true, "rename_map": [] } })),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "rename_map": { "src/a.ts": "src/b.ts" } } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "rename_map": { "src/a.ts": { "to": "src/b.ts" } } } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "rename_map": { "src/a.ts": { "to": "src/b.ts", "implements_acceptance": "no" } } } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "rename_map": { "src/a.ts": { "to": "", "implements_acceptance": false } } } }),
        ),
        // Impossible fact sets.
        evaluate(json!({ "evidence_facts": { "existing_paths": [] } })),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "existing_paths": ["src/not-referenced.ts"] } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "existing_paths": [], "orphaned_paths": ["src/a.ts"] } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "existing_paths": ["src/a.ts"], "rename_map": { "src/a.ts": { "to": "src/b.ts", "implements_acceptance": false } } } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": true, "existing_paths": [], "rename_map": { "src/other.ts": { "to": "src/b.ts", "implements_acceptance": false } } } }),
        ),
        evaluate(
            json!({ "evidence_facts": { "workspace_exists": false, "existing_paths": ["src/a.ts"] } }),
        ),
        evaluate(json!({ "project": null, "evidence_facts": { "existing_paths": ["src/a.ts"] } })),
        evaluate(
            json!({ "project": { "project_key": "demo", "workspace_path": null }, "evidence_facts": { "orphaned_paths": ["src/a.ts"] } }),
        ),
        // A float or container metadata value that would be formatted.
        evaluate(json!({ "project": null, "issue": { "metadata": { "project_key": 1.5 } } })),
        evaluate(json!({ "project": null, "issue": { "metadata": { "project_key": ["a"] } } })),
    ] {
        let error = handle(request.clone()).expect_err(&format!("{request} should be rejected"));
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}
