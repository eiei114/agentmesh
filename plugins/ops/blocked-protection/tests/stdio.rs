use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

fn run(request: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-blocked-protection"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(request).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn emits_one_reason_or_null() {
    for (input, expected) in [
        (
            include_bytes!("../testdata/flag-precedence.input.json").as_slice(),
            json!("protected:production_allowed"),
        ),
        (
            include_bytes!("../testdata/dependency-blocked.input.json").as_slice(),
            Value::Null,
        ),
    ] {
        let output = run(input);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            expected
        );
    }
}

#[test]
fn rejects_non_object_requests() {
    let output = run(b"[]");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["kind"], "invalid_request");
}

#[test]
fn raw_number_fixtures_match_python() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join("raw");
    let cases = agentmesh_ops_kit::load_parity_cases(&dir).expect("load raw parity cases");
    assert!(!cases.is_empty());
    for case in cases {
        let input = fs::read(dir.join(format!("{}.input.json", case.name))).unwrap();
        let output = run(&input);
        assert!(output.status.success(), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}: {output:?}", case.name);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            case.expected,
            "{}",
            case.name
        );
    }
}

#[test]
fn distinguishes_large_integers_and_integer_negative_zero_on_the_wire() {
    for (request, expected) in [
        (
            r#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[18446744073709551616],"runs":[],"prs":[]}"#,
            "7bd38d168bb17b50fad4218c",
        ),
        (
            r#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[18446744073709551617],"runs":[],"prs":[]}"#,
            "72c73407d560424028be57fd",
        ),
        (
            r#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[-0],"runs":[],"prs":[]}"#,
            "399a4527e8e8fd64be164c2b",
        ),
        (
            r#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[-0.0],"runs":[],"prs":[]}"#,
            "bd113b4fed230dd1278b3dc9",
        ),
    ] {
        let output = run(request.as_bytes());
        assert!(output.status.success(), "{request}: {output:?}");
        assert!(output.stderr.is_empty(), "{request}: {output:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            json!(expected),
            "{request}"
        );
    }
    assert_ne!(
        run(br#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[18446744073709551616],"runs":[],"prs":[]}"#).stdout,
        run(br#"{"op":"fingerprint","issue":{"id":"x"},"dependencies":[18446744073709551617],"runs":[],"prs":[]}"#).stdout
    );
}
