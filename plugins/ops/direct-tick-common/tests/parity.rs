use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_direct_tick_common::handle;
use agentmesh_ops_kit::{check_parity, load_parity_cases};
use serde_json::Value;

fn testdata() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata"))
}

#[test]
fn python_fixtures_match() {
    // The request carries the captured text as a JSON string, so round-tripping
    // the request through `Value` cannot change the document under test.
    check_parity(testdata(), |request| {
        handle(&request.to_string())
            .map(|document| serde_json::from_str(&document).expect("handler writes JSON"))
    })
    .expect("direct_tick_common.json_output should match the Python fixtures");
}

fn run_binary(input: &[u8]) -> (String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-direct-tick-common"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    let mut document = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        document.pop(),
        Some('\n'),
        "stdout needs one trailing newline"
    );
    (document, output.status.code().unwrap())
}

#[test]
fn stdio_writes_the_python_documents() {
    for case in load_parity_cases(testdata()).unwrap() {
        let input = fs::read(testdata().join(format!("{}.input.json", case.name))).unwrap();
        let (document, code) = run_binary(&input);
        assert_eq!(code, 0, "{}", case.name);
        assert_eq!(
            serde_json::from_str::<Value>(&document).unwrap(),
            case.expected,
            "{}",
            case.name
        );
    }
}

#[test]
fn stdio_keeps_integers_outside_the_value_range() {
    // `Value` would round both sides to the same `f64` and hide a mismatch, so
    // compare the number tokens the binary wrote with the Python fixture text.
    for name in ["whole-large-integer", "fallback-large-integer"] {
        let input = fs::read(testdata().join(format!("{name}.input.json"))).unwrap();
        let (document, code) = run_binary(&input);
        assert_eq!(code, 0, "{name}");
        let expected =
            fs::read_to_string(testdata().join(format!("{name}.expected.json"))).unwrap();
        // These fixtures hold only integers and keys without whitespace, so
        // dropping the fixture's pretty-printing makes the documents equal.
        let expected: String = expected.split_ascii_whitespace().collect();
        assert_eq!(document, expected, "{name}");
    }
}

#[test]
fn invalid_requests_use_the_kit_error_shape() {
    for invalid in [
        b"[".as_slice(),
        br#"{}"#,
        br#"{"text":null}"#,
        br#"{"text":42}"#,
        br#"not json"#,
    ] {
        let (document, code) = run_binary(invalid);
        assert_eq!(code, 2, "{}", String::from_utf8_lossy(invalid));
        assert_eq!(
            serde_json::from_str::<Value>(&document).unwrap()["error"]["kind"],
            "invalid_request"
        );
    }
}
