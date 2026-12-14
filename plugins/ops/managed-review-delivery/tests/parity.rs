use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_managed_review_delivery::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn library_matches_python() {
    let cases = load_parity_cases(&testdata()).unwrap().len();
    assert_eq!(check_parity(&testdata(), handle), Ok(cases));
}

#[test]
fn stdio_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let input = std::fs::read(testdata().join(format!("{}.input.json", case.name))).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-managed-review-delivery"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        let output = child.wait_with_output().unwrap();
        // A Python `ValueError` is a kit `failed` document and exit 1.
        let code = i32::from(case.expected.get("error").is_some());
        assert_eq!(output.status.code(), Some(code), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn non_json_request_exits_two() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-managed-review-delivery"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"not json").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
}
