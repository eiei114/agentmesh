use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{io::Write, str};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_plan_maintenance_seeds::handle_request;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn run(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-plan-maintenance-seeds"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start stdio binary");
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().expect("wait for stdio binary")
}

#[test]
fn selector_matches_python() {
    assert_eq!(check_parity(&testdata(), handle_request).unwrap(), 5);
}

#[test]
fn stdio_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = run(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert_eq!(str::from_utf8(&output.stdout).unwrap().lines().count(), 1);
        assert!(output.stdout.ends_with(b"\n"));
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_bad_json_and_shape() {
    for input in [
        "not JSON",
        "{}",
        r#"{"projects":[{"key":false}],"issues":[],"policy":{},"max_projects":1}"#,
        r#"{"projects":[{"key":"A","pending_local":[]}],"issues":[],"policy":{},"max_projects":1}"#,
    ] {
        let output = run(input.as_bytes());
        assert_eq!(output.status.code(), Some(2));
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual["error"]["kind"], "invalid_request");
    }
}
