use std::fs;
use std::path::{Path, PathBuf};

use agentmesh_ops_blocked_protection::{handle, handle_text};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn fixture_cases(dir: &Path) -> Vec<(String, String, Value)> {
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
            let input = fs::read_to_string(dir.join(format!("{name}.input.json"))).unwrap();
            let expected = serde_json::from_str::<Value>(
                &fs::read_to_string(dir.join(format!("{name}.expected.json"))).unwrap(),
            )
            .unwrap();
            (name, input, expected)
        })
        .collect()
}

#[test]
fn python_parity() {
    let fixtures = testdata();
    agentmesh_ops_kit::check_parity(&fixtures, handle)
        .expect("blocked protection classification matches Python");
}

#[test]
fn missing_id_is_invalid_request_with_exit_2() {
    let request =
        r#"{"op":"fingerprint","issue":{"title":"x"},"dependencies":[],"runs":[],"prs":[]}"#;
    let (document, code) = agentmesh_ops_kit::respond(request, handle);
    assert_eq!(code, 2);
    assert_eq!(document["error"]["kind"], "invalid_request");
    assert!(document.get("fingerprint").is_none());
}

#[test]
fn bare_issue_and_protected_reason_op_agree() {
    let issue = serde_json::json!({"status": "open"});
    let bare = handle(issue.clone()).unwrap();
    let op = handle(serde_json::json!({"op": "protected_reason", "issue": issue})).unwrap();
    assert_eq!(bare, serde_json::json!("not_blocked"));
    assert_eq!(bare, op);
}

#[test]
fn bare_issue_with_op_field_stays_classified_as_issue() {
    for (request, expected) in [
        (
            serde_json::json!({"id": "x", "status": "open", "op": "protected_reason"}),
            serde_json::json!("not_blocked"),
        ),
        (
            serde_json::json!({"id": "x", "status": "open", "op": "fingerprint"}),
            serde_json::json!("not_blocked"),
        ),
    ] {
        let input = request.to_string();
        assert_eq!(handle(request).unwrap(), expected);
        assert_eq!(handle_text(&input).unwrap(), expected);
    }
}

#[test]
fn handle_text_matches_python_fixtures() {
    for dir in [testdata(), testdata().join("raw")] {
        for (name, input, expected) in fixture_cases(&dir) {
            let actual = match handle_text(&input) {
                Ok(value) => value,
                Err(err) => err.to_json(),
            };
            assert_eq!(actual, expected, "{name}");
        }
    }
}

#[test]
fn unsupported_python_json_metadata_fails_closed() {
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
    let packed = serde_json::json!({"blocked_reason": nested}).to_string();
    let deep_packed = serde_json::json!({
        "op": "fingerprint",
        "issue": {"id": "x", "metadata": packed},
        "dependencies": [],
        "runs": [],
        "prs": []
    })
    .to_string();
    let deep_request = format!(
        r#"{{"op":"fingerprint","issue":{{"id":"x"}},"dependencies":{nested},"runs":[],"prs":[]}}"#
    );
    for (name, input) in [
        ("lone surrogate", lone.to_owned()),
        ("nested metadata value", deep_metadata),
        ("nested packed metadata", deep_packed),
        ("nested top-level request", deep_request),
    ] {
        let err = handle_text(&input).expect_err(name);
        assert_eq!(err.to_json()["error"]["kind"], "invalid_request", "{name}");
    }
}
