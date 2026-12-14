use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_published_source_reconciliation::handle;
use serde_json::Value;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-published-source-reconciliation"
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
fn stdio_returns_only_the_python_result_document() {
    for case in load_parity_cases(&testdata()).unwrap() {
        let out = stdio(&case.input.to_string());
        assert!(out.status.success(), "{}: {out:?}", case.name);
        assert!(out.stderr.is_empty(), "{}: {out:?}", case.name);
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        r#"{"operation":"unsupported"}"#,
        r#"{"operation":7}"#,
        r#"{"prs":[]}"#,
        r#"{"issue":[],"prs":[]}"#,
        r#"{"prs":[1]}"#,
        r#"{"issue":{},"prs":[],"receipt":[]}"#,
        r#"{"issue":{},"prs":[],"receipt":{"available":"yes"}}"#,
        r#"{"issue":{},"prs":[],"ledger":[]}"#,
        r#"{"issue":{},"prs":[],"ledger":{"available":"yes"}}"#,
        r#"{"issue":{},"prs":[],"ledger":{"text":7}}"#,
        r#"{"operation":"ledger_reason","head":"a"}"#,
        r#"{"operation":"digest"}"#,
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

#[test]
fn every_guard_reason_and_ledger_reason_is_covered() {
    let mut reasons = BTreeSet::new();
    for case in load_parity_cases(&testdata()).unwrap() {
        if let Some(reason) = case.expected.as_str() {
            reasons.insert(reason.to_owned());
        }
    }
    for reason in [
        "consumed_publication_receipt_invalid",
        "consumed_publication_receipt_unavailable",
        "consumed_publication_receipt_mismatch",
        "consumed_publication_source_scope_mismatch",
        "consumed_publication_not_exactly_one_merged_pr",
        "consumed_publication_pr_identity_mismatch",
        "consumed_publication_quality_unverified",
        "canonical_delivery_ledger_unavailable",
        "canonical_delivery_ledger_readonly",
        "canonical_delivery_ledger_authority_unavailable",
        "canonical_delivery_ledger_owner_mismatch",
        "canonical_delivery_ledger_continuity_mismatch",
        "canonical_delivery_ledger_invalid",
        "canonical_delivery_ledger_source_conflict",
    ] {
        assert!(reasons.contains(reason), "missing fixture for {reason}");
    }
}
