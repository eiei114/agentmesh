use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_native_blocked_recovery::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-native-blocked-recovery"))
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
        assert!(out.status.success(), "{}: {:?}", case.name, out);
        assert!(out.stderr.is_empty(), "{}: {:?}", case.name, out);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_an_unusable_request_shape() {
    for input in [
        "not JSON",
        r#"{"timeline":[],"comments":"none"}"#,
        r#"{"timeline":"cap","comments":[]}"#,
        r#"{"timeline":["blocked"],"comments":[]}"#,
        r#"{}"#,
    ] {
        let out = stdio(input);
        assert_eq!(out.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request");
    }
}

#[test]
fn stdio_rejects_a_resource_request_without_doing_it() {
    // The port owns no command: an unknown field is ignored exactly as Python's
    // `member_resumes(timeline, comments)` arguments are, and no status,
    // assignment or comment is produced.
    let out = stdio(r#"{"timeline":[],"comments":[],"commands":["issue status"]}"#);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        Value::Array(Vec::new())
    );
}
