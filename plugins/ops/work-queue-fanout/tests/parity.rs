use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, EXIT_INVALID_REQUEST};
use agentmesh_ops_work_queue_fanout::{
    handle, FORBIDDEN_FLAGS, JOB_KEY_FIELDS, JOB_SCOPE_FIELDS, LOCAL_GUARD_REASONS, ROLES,
};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_parity() {
    check_parity(&testdata(), handle).unwrap();
}

fn stdio(input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-work-queue-fanout"))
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
        let rejected =
            case.expected.pointer("/error/kind") == Some(&Value::String("failed".to_owned()));
        let out = stdio(&case.input.to_string());
        assert_eq!(
            out.status.code(),
            Some(i32::from(rejected)),
            "{}: {out:?}",
            case.name
        );
        assert!(out.stdout.ends_with(b"\n"), "{}", case.name);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, case.expected, "{}", case.name);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if rejected {
            assert_eq!(
                stderr.trim_end(),
                case.expected["error"]["message"].as_str().unwrap(),
                "{}",
                case.name
            );
        } else {
            assert!(stderr.is_empty(), "{}: {out:?}", case.name);
        }
    }
}

#[test]
fn stdio_rejects_malformed_requests() {
    for input in [
        "not JSON",
        "[]",
        r#"{"op": 7}"#,
        r#"{}"#,
        r#"{"op": "unsupported"}"#,
        r#"{"op": "load_config"}"#,
        r#"{"op": "load_config", "policy": []}"#,
        r#"{"op": "dependency_ready"}"#,
        r#"{"op": "dependency_ready", "issue": []}"#,
        r#"{"op": "conflicts", "left": {}}"#,
        r#"{"op": "conflicts", "left": [], "right": {}}"#,
        r#"{"op": "available_lane", "choices": [7]}"#,
        r#"{"op": "available_lane", "choices": ["a"], "counts": []}"#,
        r#"{"op": "available_lane", "choices": ["a"], "counts": {"a": "1"}}"#,
        r#"{"op": "available_lane", "choices": ["a"], "capacities": {"a": null}}"#,
        r#"{"op": "available_lane", "implementation_lanes": "a"}"#,
        r#"{"op": "pick_candidates", "rows": [{"role": "review", "ready": true, "source_id": "s"}], "active": [{"status": "queued"}]}"#,
        r#"{"op": "pick_candidates", "rows": [{"role": "other", "ready": true, "source_id": "s"}], "active": []}"#,
        r#"{"op": "pick_candidates", "rows": [{"role": "review", "ready": true}], "active": []}"#,
        r#"{"op": "pick_candidates", "rows": [], "active": [], "slots": "5"}"#,
        r#"{"op": "pick_candidates", "rows": [], "active": [], "role_limits": []}"#,
        r#"{"op": "pick_candidates", "rows": [{"role": "review", "ready": true, "source_id": "s"}], "active": [], "role_limits": {"review": "4"}}"#,
        r#"{"op": "job_key", "row": []}"#,
        r#"{"op": "job_key", "row": {"head": 1.5}}"#,
        r#"{"op": "job_scope"}"#,
        r#"{"op": "job_scope", "issue": []}"#,
        r#"{"op": "job_authorized", "job": {}}"#,
        r#"{"op": "job_authorized", "job": {}, "record": {}}"#,
        r#"{"op": "job_authorized", "job": {}, "record": {"candidate": {}, "scope": {}}}"#,
        r#"{"op": "local_guard_failure", "reason": 7}"#,
        r#"{"op": "local_guard_failure"}"#,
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
fn every_op_has_a_fixture() {
    let mut ops = BTreeSet::new();
    for case in load_parity_cases(&testdata()).unwrap() {
        if let Some(op) = case.input["op"].as_str() {
            ops.insert(op.to_owned());
        }
    }
    for op in [
        "load_config",
        "dependency_ready",
        "conflicts",
        "available_lane",
        "pick_candidates",
        "job_key",
        "job_scope",
        "job_authorized",
        "local_guard_failure",
    ] {
        assert!(ops.contains(op), "missing fixture for op {op}");
    }
}

fn inputs() -> Vec<Value> {
    load_parity_cases(&testdata())
        .unwrap()
        .into_iter()
        .map(|case| case.input)
        .collect()
}

#[test]
fn every_policy_reason_and_role_is_covered() {
    let reasons: BTreeSet<String> = load_parity_cases(&testdata())
        .unwrap()
        .into_iter()
        .filter(|case| case.input["op"] == "load_config")
        .filter_map(|case| {
            case.expected
                .pointer("/error/message")?
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    for reason in [
        "invalid_parallel_queue_policy",
        "invalid_parallel_queue_role_limits",
    ] {
        assert!(reasons.contains(reason), "missing fixture for {reason}");
    }
    let roles: Vec<String> = inputs()
        .into_iter()
        .filter(|input| input["op"] == "pick_candidates")
        .flat_map(|input| {
            input["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["role"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    for role in ROLES {
        assert!(
            roles.iter().any(|value| value == role),
            "missing {role} row"
        );
    }
}

#[test]
fn every_job_key_field_and_scope_field_is_covered() {
    let mut rows = Vec::new();
    let mut issues = Vec::new();
    for input in inputs() {
        match input["op"].as_str() {
            Some("job_key") => rows.push(input["row"].clone()),
            Some("job_scope") => issues.push(input["issue"].clone()),
            _ => {}
        }
    }
    for field in JOB_KEY_FIELDS {
        assert!(
            rows.iter().any(|row| row.get(field).is_some()),
            "missing job_key fixture for {field}"
        );
        assert!(
            rows.iter()
                .any(|row| row.get(field).is_some_and(|value| *value != Value::Null)),
            "missing non-null job_key fixture for {field}"
        );
    }
    for field in JOB_SCOPE_FIELDS {
        assert!(
            issues.iter().any(|issue| issue.get(field).is_some()),
            "missing job_scope fixture for {field}"
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.get(field).is_some_and(|value| *value != Value::Null)),
            "missing non-null job_scope fixture for {field}"
        );
    }
}

#[test]
fn every_forbidden_flag_and_local_guard_reason_is_covered() {
    let mut flags = Vec::new();
    for input in inputs() {
        if input["op"] == "job_authorized" {
            if let Some(metadata) = input["job"]["metadata"].as_object() {
                flags.extend(metadata.keys().cloned());
            }
        }
    }
    for flag in FORBIDDEN_FLAGS {
        assert!(
            flags.iter().any(|name| name == flag),
            "missing job_authorized fixture for {flag}"
        );
    }
    let reasons: Vec<String> = inputs()
        .into_iter()
        .filter(|input| input["op"] == "local_guard_failure")
        .filter_map(|input| input["reason"].as_str().map(str::to_owned))
        .collect();
    for reason in LOCAL_GUARD_REASONS {
        assert!(
            reasons.iter().any(|value| value == reason),
            "missing local_guard_failure fixture for {reason}"
        );
    }
}
