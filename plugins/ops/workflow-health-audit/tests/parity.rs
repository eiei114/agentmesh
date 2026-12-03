//! Parity against the vault's `audit-workflow-health.py`, plus the coverage the
//! source acceptance criteria name.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_workflow_health_audit::{
    handle, ASSIGNEE_NAME_RESOLUTION_CODE, MANAGED_REPO_WITHOUT_CI_CODE,
    UNMANAGED_REVIEW_SCOPE_CODE,
};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    let cases = check_parity(&testdata(), handle).unwrap();
    assert!(cases >= 60, "only {cases} parity cases");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-workflow-health-audit"))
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
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        match case.expected.get("error") {
            None => {
                assert!(out.status.success(), "{}: {out:?}", case.name);
                assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
            }
            Some(error) => {
                // A rejected request writes the same document the library
                // returns and exits non-zero with the message on stderr.
                let code = if error["kind"] == "invalid_request" {
                    2
                } else {
                    1
                };
                assert_eq!(out.status.code(), Some(code), "{}: {out:?}", case.name);
                assert!(!out.stderr.is_empty(), "{}", case.name);
            }
        }
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        r#"{"operation":"parse_dt","value":"2026-11-12T06:00:00Z"}"#,
        "{}",
        r#"{"op":"unsupported"}"#,
        r#"{"op":"parse_dt"}"#,
        r#"{"op":"parse_dataview_fields","text":7}"#,
        r#"{"op":"calendar_summary","since":"yesterday","files":{}}"#,
        r#"{"op":"calendar_summary","since":"2026-11-12T06:00:00Z","files":[]}"#,
        r#"{"op":"collect_log_smells","since":"2026-11-12T06:00:00Z","files":[]}"#,
        r#"{"op":"collect_log_smells","since":"2026-11-12T06:00:00Z","files":{"a.err":{"mtime":7,"text":""}}}"#,
        r#"{"op":"issue_has_project_binding","issue":[]}"#,
        r#"{"op":"projectless_review_issues","issues":[7]}"#,
        r#"{"op":"review_scope_findings","issues":[7]}"#,
        r#"{"op":"review_scope_findings","issues":[],"ci":{"eiei114/example-repo":"maybe"}}"#,
    ] {
        let out = stdio(input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
    }
}

/// Every `in_review` case of `review_scope_findings` the acceptance criteria
/// name, read from the fixtures rather than from a hand-written expectation.
fn review_scope_cases() -> Vec<(String, Value)> {
    load_parity_cases(&testdata())
        .unwrap()
        .into_iter()
        .filter(|case| case.input["op"] == "review_scope_findings")
        .map(|case| (case.name, case.expected))
        .collect()
}

fn codes(expected: &Value) -> Vec<String> {
    expected
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["code"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_unmanaged_project_is_reported_once_per_project() {
    let cases = review_scope_cases();
    let case = |name: &str| {
        let (_, expected) = cases
            .iter()
            .find(|(case, _)| case == name)
            .unwrap_or_else(|| panic!("no {name} case"));
        expected
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["code"] == UNMANAGED_REVIEW_SCOPE_CODE)
            .cloned()
            .unwrap_or_else(|| panic!("{name} has no {UNMANAGED_REVIEW_SCOPE_CODE}"))
    };

    // Two in_review issues in one unmanaged project, one done issue in another
    // and one managed issue: exactly one entry, named by the first identifier.
    let once = case("review-scope-outside-once-per-project");
    assert_eq!(
        once["detail"],
        serde_json::json!(["proj-foreign-a <- SYN-10"])
    );
    assert_eq!(once["count"], 1);

    // A human-owned project is skipped even though its work_owner is not ai.
    let human = review_scope_cases()
        .iter()
        .find(|(name, _)| name == "review-scope-human-and-ai")
        .map(|(_, expected)| expected.clone())
        .unwrap();
    assert_eq!(
        human[0]["detail"],
        serde_json::json!(["proj-foreign-c <- SYN-21"])
    );

    // A done issue in an unmanaged project is never reported.
    for (name, expected) in &cases {
        if name == "review-scope-done-pr-url-not-probed" {
            assert!(expected.as_array().unwrap().is_empty(), "{name}");
        }
    }
}

#[test]
fn a_managed_repository_is_reported_only_when_it_holds_a_review_issue() {
    let cases = review_scope_cases();
    let with_code: Vec<&(String, Value)> = cases
        .iter()
        .filter(|(_, expected)| codes(expected).contains(&MANAGED_REPO_WITHOUT_CI_CODE.to_owned()))
        .collect();
    let names: Vec<&str> = with_code.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"review-scope-ci-free"), "{names:?}");
    assert!(
        names.contains(&"review-scope-two-ci-free-repos"),
        "{names:?}"
    );
    assert!(names.contains(&"review-scope-both-findings"), "{names:?}");

    // An unknown probe result is not a finding, and neither is a repository
    // that never holds an in_review issue with a pr_url.
    for name in [
        "review-scope-ci-unknown",
        "review-scope-ci-not-probed",
        "review-scope-ci-present",
        "review-scope-no-pr-url",
        "review-scope-done-pr-url-not-probed",
        "review-scope-foreign-org-ignored",
        "review-scope-nested-project-ignored",
    ] {
        assert!(
            !names.contains(&name),
            "{name} must not report a repository"
        );
    }
}

#[test]
fn the_log_smell_window_and_phrase_cases_are_covered() {
    let cases = load_parity_cases(&testdata()).unwrap();
    let finding = |name: &str, expected: &Value| -> Vec<String> {
        expected
            .as_array()
            .unwrap_or_else(|| panic!("{name} is not a finding list"))
            .iter()
            .map(|finding| {
                assert_eq!(finding["code"], ASSIGNEE_NAME_RESOLUTION_CODE, "{name}");
                assert_eq!(finding["severity"], "warning", "{name}");
                finding["detail"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let named = |name: &str| {
        let case = cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("no {name} case"));
        finding(name, &case.expected)
    };

    assert_eq!(named("log-smells-both-phrases"), ["Ops Agent"]);
    assert!(named("log-smells-one-phrase").is_empty());
    assert!(named("log-smells-older-than-window").is_empty());
    assert_eq!(named("log-smells-window-boundary"), ["Ops Agent"]);
    assert_eq!(named("log-smells-no-matching"), ["unknown assignee"]);
    assert_eq!(named("log-smells-empty-quotes"), ["Later Name"]);
    assert_eq!(
        named("log-smells-multiline-detail"),
        ["First line\nSecond line"]
    );
    assert_eq!(
        named("log-smells-two-files"),
        ["First Agent", "Second Agent"]
    );
    assert!(named("log-smells-empty-files").is_empty());
}

/// Fixtures are synthetic: no real issue identifier, project id, repository
/// name or vault path may appear in the request or expected documents.
#[test]
fn the_fixtures_hold_no_real_identifiers() {
    let mut scanned = 0;
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.ends_with(".input.json") || name.ends_with(".expected.json")) {
            continue;
        }
        scanned += 1;
        let text = fs::read_to_string(&path).unwrap();
        for needle in [
            "DOT-",
            "01a22fb7-",
            "b8ad15fd",
            "21df59af",
            "obsidian-note",
            "4_Project",
            "Multica-Agent-Strategy",
            "daemon_task_context",
            "workspace_id",
            "C:\\\\Users",
        ] {
            assert!(
                !text.contains(needle),
                "{} holds {needle:?}",
                path.display()
            );
        }
    }
    assert!(scanned >= 120, "only {scanned} fixture files");
}
