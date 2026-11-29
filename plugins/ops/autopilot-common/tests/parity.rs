use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_autopilot_common::{handle, metadata, metadata_headroom, metadata_keys_to_add};
use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use serde_json::{json, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-autopilot-common"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn library_matches_python() {
    check_parity(&testdata(), handle).unwrap();
}

#[test]
fn binary_matches_python() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert!(output.status.success(), "{}: {:?}", case.name, output);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_invalid_requests() {
    for input in [
        "not json",
        "{}",
        r#"{"op":"as_list"}"#,
        r#"{"op":"metadata","issue":null,"key":"test"}"#,
        r#"{"op":"metadata_keys_to_add","issue":{},"keys":[1]}"#,
    ] {
        let output = stdio(input.as_bytes());
        assert_eq!(
            output.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}"
        );
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual["error"]["kind"], "invalid_request", "{input}");
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn accounting_does_not_rewrite_or_add_metadata() {
    let original = json!({"metadata":{"existing":" true "}});
    let issue = original.clone();
    let row = issue.as_object().unwrap();
    let candidates = ["existing".to_owned(), "new".to_owned()];
    assert_eq!(metadata(row, "existing", Value::Null), json!(true));
    assert_eq!(metadata_keys_to_add(row, &candidates), ["new"]);
    assert_eq!(metadata_headroom(row, &candidates), 48);
    assert_eq!(issue, original);
}
