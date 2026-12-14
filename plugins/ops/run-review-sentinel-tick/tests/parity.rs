use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_run_review_sentinel_tick::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-run-review-sentinel-tick"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input)
        .expect("request must write");
    child.wait_with_output().expect("stdio binary must finish")
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), handle).expect("sentinel cases should match Python");
    assert!(count >= 4, "expected every review-work fixture");
}

#[test]
fn binary_matches_python() {
    for case in load_parity_cases(&testdata()).expect("all parity fixtures must load") {
        let output = stdio(&serde_json::to_vec(&case.input).expect("fixture serializes"));
        assert!(output.status.success(), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_invalid_requests() {
    for input in [
        "not json",
        "[]",
        "{}",
        r#"{"delivery":[]}"#,
        r#"{"delivery":{"needs_review":"row"}}"#,
        r#"{"delivery":{"needs_review":[]},"reservations":"receipt"}"#,
        r#"{"delivery":{"needs_review":[]},"reservations":[{"exit":0,"stdout":1}]}"#,
        r#"{"delivery":{"dependencies":"lane"}}"#,
    ] {
        let output = stdio(input.as_bytes());
        assert_eq!(
            output.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}"
        );
        let actual: Value = serde_json::from_slice(&output.stdout).expect("stdout must be JSON");
        assert_eq!(actual["error"]["kind"], "invalid_request", "{input}");
        assert!(!output.stderr.is_empty(), "{input}");
    }
}
