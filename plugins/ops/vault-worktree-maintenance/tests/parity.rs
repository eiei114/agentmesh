use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_reference_fixtures_match() {
    let count = check_parity(
        &testdata(),
        agentmesh_ops_vault_worktree_maintenance::handle,
    )
    .expect("disposable baseline cases must match Python output");
    assert!(count >= 8, "expected every baseline classifier fixture");
}

#[test]
fn stdio_binary_matches_every_fixture() {
    let cases = load_parity_cases(&testdata()).expect("all parity fixtures must load");
    for case in cases {
        let mut child = Command::new(env!(
            "CARGO_BIN_EXE_agentmesh-ops-vault-worktree-maintenance"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
        serde_json::to_writer(child.stdin.as_mut().expect("stdin is piped"), &case.input)
            .expect("fixture must serialize");
        drop(child.stdin.take());
        let output = child.wait_with_output().expect("stdio binary must finish");
        assert!(
            output.status.success(),
            "case {} exited {:?}: {}",
            case.name,
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty(), "case {}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "case {}", case.name);
    }
}

#[test]
fn missing_parent_evidence_is_rejected_with_exit_2() {
    let request = serde_json::json!({
        "subject": agentmesh_ops_vault_worktree_maintenance::EMPTY_BASELINE,
        "tree": "fixture-tree-a",
        "parents": ["fixture-parent-a"],
    });
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-vault-worktree-maintenance"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("stdio binary must start");
    serde_json::to_writer(child.stdin.as_mut().expect("stdin is piped"), &request)
        .expect("request must serialize");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("stdio binary must finish");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).expect("stdout must be JSON");
    assert_eq!(response["error"]["kind"], "invalid_request");

    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-vault-worktree-maintenance"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("stdio binary must start");
    child
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(b"[]")
        .expect("request must write");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("stdio binary must finish");
    assert_eq!(output.status.code(), Some(2));
}
