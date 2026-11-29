use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_dependabot::handle;
use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::Value;

fn testdata() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata"))
}

#[test]
fn matches_python_oracle() {
    check_parity(testdata(), handle).expect("Python fixture parity");
}

fn run_binary(input: &[u8]) -> (Value, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-dependabot"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    (
        serde_json::from_slice(&output.stdout).unwrap(),
        output.status.code().unwrap(),
    )
}

#[test]
fn stdio_returns_oracle_documents_and_exit_codes() {
    for case in load_parity_cases(testdata()).unwrap() {
        let code = if case.expected.get("error").is_some() {
            1
        } else {
            0
        };
        assert_eq!(
            run_binary(&serde_json::to_vec(&case.input).unwrap()),
            (case.expected, code),
            "{}",
            case.name,
        );
    }
    for invalid in [b"{".as_slice(), br#"{"op":"version"}"#, br#"{"op":"nope"}"#] {
        let (document, code) = run_binary(invalid);
        assert_eq!(code, 2);
        assert_eq!(document["error"]["kind"], "invalid_request");
    }
}
