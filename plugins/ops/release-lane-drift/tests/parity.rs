use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_release_lane_drift::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-release-lane-drift"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdio_returns_only_the_python_result_document() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let out = stdio(&case.input.to_string());
        assert!(out.status.success(), "{}: {out:?}", case.name);
        assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        r#"{"operation":7}"#,
        r#"{}"#,
        r#"{"operation":"unsupported"}"#,
        r#"{"operation":"parse_semver","value":7}"#,
        r#"{"operation":"clean","cell":[]}"#,
        r#"{"operation":"cells"}"#,
        r#"{"operation":"extract_github_repo","value":null}"#,
        r#"{"operation":"parse_projects","text":7}"#,
        r#"{"operation":"workflow_triggers","raw":[]}"#,
        r#"{"operation":"auto_release_trigger","workflow":[]}"#,
        r#"{"operation":"dispatch_entrypoint","triggers":7}"#,
        r#"{"operation":"dispatch_entrypoint","triggers":"workflow_run","workflows":[]}"#,
        r#"{"operation":"dispatch_entrypoint","triggers":"workflow_run","workflows":{"a.yml":7}}"#,
        r#"{"operation":"evaluate","report":[]}"#,
        r#"{"operation":"evaluate","report":{"key":"k","project_id":"p","repo":"o/r"}}"#,
        r#"{"operation":"evaluate","report":{"key":"k","project_id":"p","repo":"o/r","package":"p","errors":7}}"#,
        r#"{"operation":"evaluate","report":{"key":"k","project_id":"p","repo":"o/r","package":"p","errors":[7]}}"#,
        r#"{"operation":"evaluate","report":{"key":"k","project_id":"p","repo":"o/r","package":"p"},"offline":"yes"}"#,
        r#"{"operation":"build_issue_body","reports":{}}"#,
        r#"{"operation":"build_issue_body","reports":[1]}"#,
    ] {
        let out = stdio(input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
    }
}

fn expected_states() -> BTreeSet<String> {
    let mut states = BTreeSet::new();
    for case in load_parity_cases(&testdata()).unwrap() {
        if case.input["operation"] == "evaluate" {
            if let Some(state) = case.expected["state"].as_str() {
                states.insert(state.to_owned());
            }
        }
    }
    states
}

#[test]
fn every_evaluate_state_is_covered() {
    let states = expected_states();
    for state in [
        "unavailable",
        "invalid_version",
        "no_release_workflow",
        "push_trigger",
        "not_dispatchable",
        "unpublished_package",
        "ahead_of_npm",
        "npm_ahead",
        "missing_tag",
        "stale_tag",
        "tag_ahead",
        "in_sync",
    ] {
        assert!(states.contains(state), "missing fixture for state {state}");
    }
    for state in agentmesh_ops_release_lane_drift::DRIFT_STATES {
        assert!(
            states.contains(state),
            "missing fixture for drift state {state}"
        );
    }
}

#[test]
fn every_dispatch_note_is_covered() {
    let mut notes = BTreeSet::new();
    for case in load_parity_cases(&testdata()).unwrap() {
        if case.input["operation"] == "dispatch_entrypoint" {
            if let Some(note) = case.expected["note"].as_str() {
                notes.insert(note.to_owned());
            }
        }
    }
    for note in [
        "",
        "release workflow is not reachable from workflow_dispatch",
        "workflow_run gate without a readable request workflow name",
        "workflow_run gate; dispatch release-request.yml instead",
        "workflow_run gate names 'Release Request' but release-request.yml is absent",
        "release-request.yml is not dispatchable (triggers: push)",
    ] {
        assert!(notes.contains(note), "missing fixture for note {note:?}");
    }
}
