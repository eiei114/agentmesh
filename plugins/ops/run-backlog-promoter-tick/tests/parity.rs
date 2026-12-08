//! Parity against the vault's `run-backlog-promoter-tick.py`, plus the
//! coverage the source acceptance criteria name.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_run_backlog_promoter_tick::{
    handle, HEALTH_FAST_EXIT, HEALTH_NO_CANDIDATE, HEALTH_PROMOTED, HEALTH_REVIEW_DRAIN_MODE,
    REASON_APPLY_FAILED, REASON_SELECTOR_FAILED,
};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    let cases = check_parity(&testdata(), handle).expect("tick summary matches Python");
    assert!(cases >= 30, "only {cases} parity cases");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-run-backlog-promoter-tick"
    ))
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
fn stdio_writes_only_the_python_result_document() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let out = stdio(&case.input.to_string());
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        // A summary document reports step failures in-band, so even a failed
        // tick is a successful run of the port.
        assert!(out.status.success(), "{}: {out:?}", case.name);
        assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        "{}",
        r#"{"drain_active":false,"steps":[]}"#,
        r#"{"drain_active":"false","steps":{}}"#,
        r#"{"steps":{"metadata_compact":{"exit":0,"stdout":"{}"}}}"#,
        r#"{"steps":{"metadata_compact":{"exit":"0","stdout":"{}"}}}"#,
        r#"{"steps":{"metadata_compact":{"exit":0,"stdout":7}}}"#,
    ] {
        let out = stdio(input);
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_INVALID_REQUEST)),
            "{input}: {out:?}"
        );
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["error"]["kind"], "invalid_request", "{input}");
        assert!(!out.stderr.is_empty(), "{input}");
    }
}

/// Every outcome label the port can produce has at least one fixture, read from
/// the fixtures rather than from a hand-written expectation.
#[test]
fn every_outcome_label_is_covered() {
    let cases = load_parity_cases(&testdata()).unwrap();
    let healths: Vec<&str> = cases
        .iter()
        .filter_map(|case| case.expected.get("health").and_then(Value::as_str))
        .collect();
    for health in [
        HEALTH_FAST_EXIT,
        HEALTH_NO_CANDIDATE,
        HEALTH_REVIEW_DRAIN_MODE,
        HEALTH_PROMOTED,
    ] {
        assert!(healths.contains(&health), "no {health} case");
    }
    let reasons: Vec<&str> = cases
        .iter()
        .filter_map(|case| case.expected.get("reason").and_then(Value::as_str))
        .collect();
    for reason in [REASON_SELECTOR_FAILED, REASON_APPLY_FAILED] {
        assert!(reasons.contains(&reason), "no {reason} case");
    }

    // A failed promotion still labels the tick `promoted` and reports `ok:false`.
    let rollup = cases
        .iter()
        .find(|case| case.name == "promoted-failed-rollup")
        .expect("rollup fixture");
    assert_eq!(rollup.expected["ok"], Value::Bool(false));
    assert_eq!(rollup.expected["health"], HEALTH_PROMOTED);
    assert_eq!(rollup.expected["promoted"], 1);

    // Drain mode never reports the supply stage it skipped.
    for case in &cases {
        if case.input["drain_active"] == Value::Bool(true) {
            assert!(
                case.expected["steps"].get("supply_topup").is_none(),
                "{}",
                case.name
            );
        }
    }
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
            "01a22c84",
            "01a252fb",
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
    assert!(scanned >= 60, "only {scanned} fixture files");
}
