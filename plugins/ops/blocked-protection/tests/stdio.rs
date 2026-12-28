use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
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

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn fixture_cases(dir: &Path) -> Vec<(String, Vec<u8>, Value)> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter_map(|name| name.strip_suffix(".expected.json").map(str::to_owned))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures in {}", dir.display());
    names
        .into_iter()
        .map(|name| {
            let input = fs::read(dir.join(format!("{name}.input.json"))).unwrap();
            let expected = serde_json::from_str::<Value>(
                &fs::read_to_string(dir.join(format!("{name}.expected.json"))).unwrap(),
            )
            .unwrap();
            (name, input, expected)
        })
        .collect()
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
fn stdio_matches_python_fixtures() {
    for dir in [testdata(), testdata().join("raw")] {
        for (name, input, expected) in fixture_cases(&dir) {
            let output = run(&input);
            let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(actual, expected, "{name}");
            if expected.get("error").is_some() {
                assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
            } else {
                assert!(output.status.success(), "{name}: {output:?}");
                assert!(output.stderr.is_empty(), "{name}: {output:?}");
            }
        }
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

#[test]
fn unsupported_python_json_fails_closed_on_stdio() {
    let lone = r#"{"op":"fingerprint","issue":{"id":"x","metadata":"{\"blocked_reason\":\"ok\",\"note\":\"\\ud800\"}"},"dependencies":[],"runs":[],"prs":[]}"#;
    let nested = format!("{}{}", "[".repeat(129), "]".repeat(129));
    let deep_metadata = serde_json::json!({
        "op": "fingerprint",
        "issue": {"id": "x", "metadata": {"blocked_reason": nested}},
        "dependencies": [],
        "runs": [],
        "prs": []
    })
    .to_string();
    for (name, input) in [
        ("lone surrogate", lone.to_owned()),
        ("nested metadata value", deep_metadata),
    ] {
        let output = run(input.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["error"]["kind"], "invalid_request", "{name}");
        assert!(response.get("fingerprint").is_none(), "{name}");
    }
}
