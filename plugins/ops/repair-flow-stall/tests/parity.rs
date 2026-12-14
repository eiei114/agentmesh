use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_repair_flow_stall::{handle, SKIP_REASONS};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    let cases = check_parity(&testdata(), handle).unwrap();
    assert!(cases > 50, "only {cases} parity cases");
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-repair-flow-stall"))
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
        r#"{"operation":"parse_time","value":"2026-11-12T06:00:00Z"}"#,
        r#"{}"#,
        r#"{"op":"unsupported"}"#,
        r#"{"op":"ledger_rows"}"#,
        r#"{"op":"ledger_rows","now":"2026-11-02T06:00:00Z","files":[]}"#,
        r#"{"op":"ledger_rows","now":"yesterday","files":{}}"#,
        r#"{"op":"ledger_rows","now":"2026-11-02T06:00:00Z","files":{"ticks-2026-11.jsonl":"a"}}"#,
        r#"{"op":"ledger_rows","now":"2026-11-02T06:00:00Z","files":{"ticks-2026-11.jsonl":[7]}}"#,
        r#"{"op":"flow_status","now":"2026-11-12T06:00:00Z","rows":[7]}"#,
        r#"{"op":"flow_status","now":"2026-11-12T06:00:00Z","rows":[{"_at":"yesterday"}]}"#,
        r#"{"op":"eligible","issue":[],"now":"2026-11-12T06:00:00Z","stale_hours":6}"#,
        r#"{"op":"eligible","issue":{},"now":"2026-11-12T06:00:00Z"}"#,
        r#"{"op":"load_policy","policy":[]}"#,
        r#"{"op":"rank","issues":[7]}"#,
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

/// The acceptance criteria require every skip reason to appear in a fixture.
#[test]
fn every_eligible_skip_reason_is_covered() {
    let mut reasons = BTreeSet::new();
    let mut allowed = 0;
    for case in load_parity_cases(&testdata()).unwrap() {
        if case.input["op"] != "eligible" {
            continue;
        }
        match case.expected.as_str() {
            Some(reason) => {
                reasons.insert(reason.to_owned());
            }
            None => {
                assert!(case.expected.is_null(), "{}: {case:?}", case.name);
                allowed += 1;
            }
        }
    }
    for reason in SKIP_REASONS {
        assert!(reasons.contains(reason), "no fixture for {reason}");
    }
    assert!(allowed >= 3, "only {allowed} eligible fixtures");
}

/// The stall boundary cases the acceptance criteria name.
#[test]
fn the_stall_boundary_cases_are_covered() {
    let mut stalled = BTreeSet::new();
    let mut no_ledger = false;
    for case in load_parity_cases(&testdata()).unwrap() {
        if case.input["op"] != "flow_status" {
            continue;
        }
        if case.expected["reason"] == "no_ledger" {
            no_ledger = true;
            continue;
        }
        stalled.insert((
            case.expected["stalled"].as_bool().unwrap(),
            case.expected["minutes_without_work"].as_i64().unwrap(),
        ));
    }
    assert!(no_ledger, "no no_ledger fixture");
    assert!(stalled.contains(&(false, 59)), "{stalled:?}");
    assert!(stalled.contains(&(true, 60)), "{stalled:?}");
}

/// Every rank tier, and a tie broken by the timestamps, appear in a fixture.
#[test]
fn every_rank_tier_is_covered() {
    let mut tiers = BTreeSet::new();
    let mut tied = false;
    for case in load_parity_cases(&testdata()).unwrap() {
        if case.input["op"] != "rank" {
            continue;
        }
        let keys = case.expected["keys"].as_array().unwrap();
        let mut seen: Vec<(i64, String)> = Vec::new();
        for key in keys {
            let tier = key[0].as_i64().unwrap();
            let touched = key[1].as_str().unwrap().to_owned();
            tiers.insert(tier);
            seen.push((tier, touched));
        }
        if seen
            .iter()
            .enumerate()
            .any(|(index, key)| seen[index + 1..].contains(key))
        {
            tied = true;
        }
        assert_eq!(keys.len(), case.input["issues"].as_array().unwrap().len());
    }
    for tier in 0..=3 {
        assert!(tiers.contains(&tier), "no fixture for tier {tier}");
    }
    assert!(tied, "no fixture with a tier and timestamp tie");
}

/// Fixtures are synthetic: no real issue identifier, vault path, state
/// directory or Multica id may appear in the request or expected documents.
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
            "obsidian-note",
            "Multica-Agent-Strategy/Registry",
            "daemon_task_context",
            "01a22fb7-",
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
    assert!(scanned > 100, "only {scanned} fixture files");
}
