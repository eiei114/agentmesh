use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_blocked_recovery_common::{assessment_context, handle, handle_json};
use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use serde_json::{value::RawValue, Value};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_python_fixtures() {
    check_parity(&testdata(), handle).unwrap();
}

/// The value Python returns for `original_required_capabilities.value`, read
/// from the JSON text so a rounded `f64` cannot compare equal.
fn capability_value(context: &str) -> String {
    let context: BTreeMap<String, &RawValue> = serde_json::from_str(context).unwrap();
    let capabilities: BTreeMap<String, &RawValue> =
        serde_json::from_str(context["original_required_capabilities"].get()).unwrap();
    capabilities["value"].get().to_owned()
}

#[test]
fn library_returns_the_python_integer_unchanged() {
    // `check_parity` compares parsed Values, so it cannot see this difference:
    // the public reader has to be probed on its own, as the reviewer did.
    for (name, expected) in [
        ("large-integer-serialized-context", "18446744073709551617"),
        (
            "wide-integer-serialized-context",
            "123456789012345678901234567890",
        ),
    ] {
        let request: Value = serde_json::from_slice(
            &fs::read(testdata().join(format!("{name}.input.json"))).unwrap(),
        )
        .unwrap();
        let context = assessment_context(&request["issue"]).expect(name);
        assert_eq!(capability_value(context.as_str()), expected, "{name}");
    }
}

#[test]
fn raw_reader_returns_the_python_integer_unchanged() {
    for (name, expected) in [
        ("large-integer-context", "18446744073709551617"),
        ("large-integer-serialized-context", "18446744073709551617"),
    ] {
        let input = fs::read_to_string(testdata().join(format!("{name}.input.json"))).unwrap();
        let context = handle_json(&input).unwrap();
        assert_eq!(capability_value(context.as_str()), expected, "{name}");
    }
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-blocked-recovery-common"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn binary_returns_one_result_per_request() {
    for case in load_parity_cases(&testdata()).unwrap() {
        // Feed the original wire bytes, not a parsed and reserialized request.
        let input = fs::read(testdata().join(format!("{}.input.json", case.name))).unwrap();
        let output = stdio(&input);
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
fn binary_preserves_large_integer_on_the_wire() {
    for (name, expected) in [
        ("large-integer-context", "18446744073709551617"),
        ("large-integer-serialized-context", "18446744073709551617"),
        (
            "wide-integer-serialized-context",
            "123456789012345678901234567890",
        ),
    ] {
        let input = fs::read(testdata().join(format!("{name}.input.json"))).unwrap();
        let output = stdio(&input);
        assert!(output.status.success(), "{name}: {output:?}");
        // Comparing parsed Values alone can hide the same rounding on both sides.
        let context = std::str::from_utf8(&output.stdout).unwrap();
        assert_eq!(capability_value(context), expected, "{name}");
    }
}

#[test]
fn binary_rejects_invalid_wire_requests() {
    for input in [
        "not json",
        r#"{"op":"unknown"}"#,
        r#"{"op":"owns_blocked"}"#,
        r#"{"op":"assessment_context","issue":null}"#,
        r#"{"op":"assessment_context","issue":{}} {}"#,
    ] {
        let output = stdio(input.as_bytes());
        assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
        assert!(!output.stderr.is_empty());
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(document["error"]["kind"], "invalid_request");
    }
}
