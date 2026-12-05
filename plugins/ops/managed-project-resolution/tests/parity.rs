//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` names the registry-join fixtures whose projects these
//! requests carry and the exact `resolve_managed_project` /
//! `projects_by_multica_id` calls behind each expected file.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use agentmesh_ops_managed_project_resolution::{
    handle_request, projects_by_multica_id, resolve_managed_project, ManagedProject,
};
use serde_json::{json, Map, Value};

const BUILD_ID: &str = "11111111-2222-3333-4444-555555555555";
const PORTFOLIO_ID: &str = "22222222-3333-4444-5555-666666666666";

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("fixtures should load")
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-managed-project-resolution"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn project(key: &str, multica_project_id: &str) -> ManagedProject {
    ManagedProject {
        key: key.to_owned(),
        multica_project_id: multica_project_id.to_owned(),
        project_name: format!("{key} project"),
        workspace_path: format!("workspace-{key}"),
        status: "active".to_owned(),
        priority: "high".to_owned(),
        lead: "lead".to_owned(),
        notes: String::new(),
        obsidian_project_path: format!("projects/{key}"),
        local_issue_dir: format!("issues/{key}"),
        local_issue_glob: "*.md".to_owned(),
        import_enabled: true,
    }
}

fn registry(entries: &[(&str, &str)]) -> BTreeMap<String, ManagedProject> {
    entries
        .iter()
        .map(|(key, id)| ((*key).to_owned(), project(key, id)))
        .collect()
}

fn issue(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), handle_request).expect("every case must match Python");
    assert_eq!(count, cases().len());
    assert_eq!(count, 16);
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_a_malformed_request_with_exit_two() {
    for text in [
        "not json",
        "[]",
        r#"{"projects":{}}"#,
        r#"{"op":7,"projects":{}}"#,
        r#"{"op":"resolve_everything"}"#,
        r#"{"op":"projects_by_multica_id"}"#,
        r#"{"op":"projects_by_multica_id","projects":[]}"#,
        r#"{"op":"resolve_managed_project","projects":{}}"#,
        r#"{"op":"resolve_managed_project","issue":[],"projects":{}}"#,
        r#"{"op":"resolve_managed_project","issue":{},"projects":{"core":{}}}"#,
        r#"{"op":"resolve_managed_project","issue":{},"projects":{},"projects_by_id":[]}"#,
        r#"{"op":"resolve_managed_project","issue":{},"projects":{},"project_key":7}"#,
        r#"{"op":"resolve_managed_project","issue":{"project_id":["x"]},"projects":{}}"#,
    ] {
        let output = stdio(text.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{text}: {output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{text}"
        );
    }
}

/// The metadata `project_key` is checked first and wins over the project ID.
#[test]
fn key_first_resolution() {
    let projects = registry(&[("build", BUILD_ID), ("portfolio", PORTFOLIO_ID)]);
    let resolved = resolve_managed_project(
        &issue(json!({ "project_id": BUILD_ID })),
        &projects,
        "portfolio",
        None,
    )
    .unwrap()
    .expect("the key branch must win");
    assert_eq!(resolved.key, "portfolio");
    // A key the registry does not hold falls through to the ID branch.
    let resolved = resolve_managed_project(
        &issue(json!({ "project_id": BUILD_ID })),
        &projects,
        "ghost",
        None,
    )
    .unwrap()
    .expect("the ID branch must resolve");
    assert_eq!(resolved.key, "build");
    // The key is stripped, so a padded key still matches.
    let resolved = resolve_managed_project(&issue(json!({})), &projects, "  portfolio  ", None)
        .unwrap()
        .expect("a padded key must still match");
    assert_eq!(resolved.key, "portfolio");
}

/// A whitespace-only key skips the key branch instead of matching a blank row.
#[test]
fn whitespace_only_key_never_matches() {
    let projects = registry(&[("build", BUILD_ID), ("", "")]);
    for key in ["", " ", "\t", "  \n "] {
        let resolved = resolve_managed_project(
            &issue(json!({ "project_id": BUILD_ID })),
            &projects,
            key,
            None,
        )
        .unwrap()
        .expect("the ID branch must resolve");
        assert_eq!(resolved.key, "build", "key {:?}", key);
    }
}

/// `None`, `""` and a missing `project_id` all look up the empty string.
#[test]
fn empty_and_absent_project_id() {
    let projects = registry(&[("build", BUILD_ID), ("core", "")]);
    for value in [
        json!({}),
        json!({"project_id": null}),
        json!({"project_id": ""}),
    ] {
        assert!(
            resolve_managed_project(&issue(value.clone()), &projects, "", None)
                .unwrap()
                .is_none(),
            "{value}"
        );
    }
    // An unknown ID resolves to nothing as well.
    assert!(resolve_managed_project(
        &issue(json!({"project_id": "33333333-4444-5555-6666-777777777777"})),
        &projects,
        "",
        None
    )
    .unwrap()
    .is_none());
}

/// The index drops empty IDs, so a project without one can never be found by ID.
#[test]
fn dropped_empty_id_entry() {
    let projects = registry(&[("build", BUILD_ID), ("core", ""), ("other", "")]);
    let index = projects_by_multica_id(&projects);
    assert_eq!(index.len(), 1);
    assert_eq!(index[BUILD_ID].key, "build");
    assert!(projects_by_multica_id(&registry(&[("core", "")])).is_empty());
}

/// A caller-supplied index wins and is never completed from the projects map.
#[test]
fn caller_supplied_index() {
    let projects = registry(&[("build", BUILD_ID), ("portfolio", PORTFOLIO_ID)]);
    let mut supplied = BTreeMap::new();
    supplied.insert(BUILD_ID.to_owned(), projects["portfolio"].clone());
    let resolved = resolve_managed_project(
        &issue(json!({ "project_id": BUILD_ID })),
        &projects,
        "",
        Some(&supplied),
    )
    .unwrap()
    .expect("the supplied index must be used");
    assert_eq!(resolved.key, "portfolio");

    let empty = BTreeMap::new();
    assert!(resolve_managed_project(
        &issue(json!({ "project_id": BUILD_ID })),
        &projects,
        "",
        Some(&empty)
    )
    .unwrap()
    .is_none());
}

/// No fixture carries a real issue key, agent name or vault path.
#[test]
fn fixtures_are_synthetic() {
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".json") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap().to_lowercase();
        for needle in ["dot-", "4_project", "multica-agent-strategy", "c:/", "c:\\"] {
            assert!(
                !text.contains(needle),
                "{} must stay synthetic: {needle}",
                path.display()
            );
        }
    }
}
