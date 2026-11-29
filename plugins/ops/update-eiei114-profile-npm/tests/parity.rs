use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_update_eiei114_profile_npm::handle;
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    assert_eq!(check_parity(&testdata(), handle).unwrap(), 4);
}

fn run_stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-update-eiei114-profile-npm"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn stdio_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = run_stdio(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            case.expected,
            "{}",
            case.name
        );
    }
}

#[test]
fn stdio_rejects_invalid_requests() {
    for input in [
        b"{".to_vec(),
        serde_json::to_vec(&json!({"rows": []})).unwrap(),
        serde_json::to_vec(&json!({
            "rows": [], "as_of": "2025-02-29", "maintainer": "demo",
            "top_n": 10, "period": "last-month"
        }))
        .unwrap(),
    ] {
        let output = run_stdio(&input);
        assert_eq!(output.status.code(), Some(2));
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(document["error"]["kind"], "invalid_request");
    }
}
