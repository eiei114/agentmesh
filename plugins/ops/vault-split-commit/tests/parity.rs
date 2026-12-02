use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase, EXIT_INVALID_REQUEST};
use agentmesh_ops_vault_split_commit::handle;
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("Python parity fixtures must load")
}

fn case<'a>(cases: &'a [ParityCase], name: &str) -> &'a ParityCase {
    cases
        .iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("missing fixture {name}"))
}

#[test]
fn library_matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 30, "expected coverage for every operation");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-vault-split-commit"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("stdio binary must start");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input.as_bytes())
        .expect("request must be written");
    child.wait_with_output().expect("stdio binary must finish")
}

#[test]
fn stdio_matches_every_python_fixture() {
    for case in cases() {
        let output = stdio(&case.input.to_string());
        if case.expected.get("error").is_some() {
            // The kit writes the rejected request's message to stderr; the
            // other fixtures are successful results with a silent stderr.
            assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
            assert!(output.stderr.ends_with(b"\n"), "{}: {output:?}", case.name);
        } else {
            assert!(output.status.success(), "{}: {output:?}", case.name);
            assert!(output.stderr.is_empty(), "{}: {output:?}", case.name);
        }
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value =
            serde_json::from_slice(&output.stdout).expect("stdout must be one JSON document");
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn missing_mode_exits_two_with_the_python_message() {
    let output = stdio(&case(&cases(), "plan-invocation-no-mode").input.to_string());
    assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_REQUEST)));
    let error: Value = serde_json::from_slice(&output.stdout).expect("stdout is JSON");
    assert_eq!(error["error"]["kind"], "invalid_request");
    assert_eq!(
        error["error"]["message"],
        "Specify --dry-run, --apply, or --audit-stale"
    );
}

#[test]
fn every_parse_flag_is_covered() {
    let mut flags = BTreeSet::new();
    for case in cases() {
        if case.input["op"] != "plan_invocation" {
            continue;
        }
        for argument in case.input["args"].as_array().expect("args array") {
            let argument = argument.as_str().expect("string argument");
            let flag = argument.split('=').next().unwrap_or(argument);
            if flag.starts_with("--") {
                flags.insert(flag.to_owned());
            }
        }
    }
    for flag in [
        "--root",
        "--dry-run",
        "--apply",
        "--push",
        "--push-now",
        "--trigger",
        "--path",
        "--co-author",
        "--no-feedback",
        "--audit-stale",
        "--json",
    ] {
        assert!(flags.contains(flag), "missing fixture for {flag}");
    }
}

#[test]
fn record_feedback_matrix_is_covered() {
    let cases = cases();
    for (name, expected) in [
        ("plan-invocation-dry-run", false),
        ("plan-invocation-apply", true),
        ("plan-invocation-apply-no-feedback", false),
    ] {
        assert_eq!(
            case(&cases, name).expected["record_feedback"],
            Value::Bool(expected),
            "{name}"
        );
    }
}

#[test]
fn exit_code_reasons_are_covered() {
    let cases = cases();
    for name in [
        "exit-code-error",
        "exit-code-bucket-count",
        "exit-code-refusing-non-main",
    ] {
        assert_eq!(case(&cases, name).expected, Value::from(1), "{name}");
    }
    for name in [
        "exit-code-clean",
        "exit-code-near-miss-bucket-count",
        "exit-code-near-miss-refusing",
    ] {
        assert_eq!(case(&cases, name).expected, Value::from(0), "{name}");
    }
}

#[test]
fn render_text_scenarios_are_covered() {
    let cases = cases();
    let applied = case(&cases, "render-text-applied");
    let stdout = applied.expected["stdout"].as_str().expect("stdout string");
    assert!(
        stdout.contains("excluded: credentials.json, .env"),
        "{stdout}"
    );
    assert!(stdout.contains("commits:\n  1111111 "), "{stdout}");
    assert!(stdout.contains("pushed: origin/main"), "{stdout}");
    assert_eq!(applied.expected["stderr"], Value::from(""));

    let dry_run = case(&cases, "render-text-dry-run");
    let stdout = dry_run.expected["stdout"].as_str().expect("stdout string");
    assert!(stdout.contains("  (dry-run) "), "{stdout}");
    assert!(!stdout.contains("pushed: "), "{stdout}");

    let error = case(&cases, "render-text-error");
    assert_eq!(
        error.expected["stderr"],
        Value::from("error: vault root is not a git repository\n")
    );

    let empty = case(&cases, "render-text-empty-excluded");
    assert!(!empty.expected["stdout"]
        .as_str()
        .expect("stdout string")
        .contains("excluded:"));

    // A missing key and an empty collection must render identically.
    assert_eq!(
        case(&cases, "render-text-null-keys").expected["stdout"],
        empty.expected["stdout"]
    );

    let deferred = case(&cases, "render-text-push-deferred");
    assert_eq!(
        deferred.expected["stdout"]
            .as_str()
            .expect("stdout string")
            .lines()
            .last(),
        Some("push_deferred: true (interval guard; commits local)")
    );

    let skipped = case(&cases, "render-text-skipped");
    assert!(skipped.expected["stdout"]
        .as_str()
        .expect("stdout string")
        .contains("skipped: refusing non-main branch: feature"));
}

#[test]
fn audit_rendering_and_status_are_covered() {
    let cases = cases();
    let stale = case(&cases, "render-audit-text-stale").expected.clone();
    assert_eq!(
        stale,
        Value::from(
            "stale=True\neligible_paths=2\n- notes/alpha.md (30h)\n- notes/beta.md (26.5h)\n"
        )
    );
    assert_eq!(
        case(&cases, "render-audit-text-clean").expected,
        Value::from("stale=False\neligible_paths=0\n")
    );
    assert_eq!(
        case(&cases, "audit-exit-code-stale").expected,
        Value::from(1)
    );
    assert_eq!(
        case(&cases, "audit-exit-code-clean").expected,
        Value::from(0)
    );
    assert_eq!(
        case(&cases, "audit-exit-code-missing-stale").expected,
        Value::from(0)
    );
}

#[test]
fn persist_request_paths_are_covered() {
    let cases = cases();
    assert_eq!(
        case(&cases, "persist-request-not-applied").expected,
        Value::Null
    );
    let defaults = case(&cases, "persist-request-defaults").expected.clone();
    assert_eq!(defaults["apply"], Value::Bool(true));
    assert_eq!(defaults["dry_run"], Value::Bool(false));
    assert_eq!(defaults["push"], Value::Bool(true));
    assert_eq!(defaults["trigger"], Value::from("script"));
    assert_eq!(defaults["record_feedback"], Value::Bool(true));
    assert_eq!(defaults["push_now"], Value::Bool(false));
    assert_eq!(defaults["paths"], Value::Null);
    assert_eq!(defaults["co_author"], Value::from(""));

    let explicit = case(&cases, "persist-request-explicit").expected.clone();
    assert_eq!(explicit["push"], Value::Bool(false));
    assert_eq!(explicit["record_feedback"], Value::Bool(false));
    assert_eq!(explicit["paths"], Value::from(vec!["notes/alpha.md"]));

    for name in ["persist-request-root-null", "persist-request-root-blank"] {
        assert_eq!(case(&cases, name).expected["root"], Value::Null, "{name}");
    }
}
