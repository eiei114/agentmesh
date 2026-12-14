use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_dependabot::handle;
use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::value::RawValue;
use serde_json::Value;

fn testdata() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata"))
}

#[test]
fn matches_python_oracle() {
    check_parity(testdata(), |request| {
        handle(&request.to_string()).map(|document| serde_json::from_str(&document).unwrap())
    })
    .expect("Python fixture parity");
}

fn run_binary(input: &[u8]) -> (String, i32) {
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
        String::from_utf8(output.stdout).unwrap(),
        output.status.code().unwrap(),
    )
}

#[test]
fn stdio_returns_oracle_documents_and_exit_codes() {
    for dir in [testdata().to_path_buf(), testdata().join("wire")] {
        for case in load_parity_cases(&dir).unwrap() {
            let input = fs::read(dir.join(format!("{}.input.json", case.name))).unwrap();
            let (document, code) = run_binary(&input);
            assert_eq!(
                code,
                i32::from(case.expected.get("error").is_some()),
                "{}",
                case.name
            );
            if case.input["op"] == "version" && code == 0 {
                // Value could round a large integer to f64 on both sides.
                // Compare the actual integer tokens to the Python oracle.
                fn parse_version(document: &str) -> (String, [&RawValue; 3]) {
                    serde_json::from_str(document).unwrap()
                }
                let expected =
                    fs::read_to_string(dir.join(format!("{}.expected.json", case.name))).unwrap();
                let (prefix, parts) = parse_version(&document);
                let (want_prefix, want_parts) = parse_version(&expected);
                assert_eq!(prefix, want_prefix, "{}", case.name);
                assert_eq!(
                    parts.map(RawValue::get),
                    want_parts.map(RawValue::get),
                    "{}",
                    case.name
                );
            } else {
                assert_eq!(
                    serde_json::from_str::<Value>(&document).unwrap(),
                    case.expected,
                    "{}",
                    case.name
                );
            }
        }
    }
    for invalid in [b"{".as_slice(), br#"{"op":"version"}"#, br#"{"op":"nope"}"#] {
        let (document, code) = run_binary(invalid);
        assert_eq!(code, 2);
        assert_eq!(
            serde_json::from_str::<Value>(&document).unwrap()["error"]["kind"],
            "invalid_request"
        );
    }
}
