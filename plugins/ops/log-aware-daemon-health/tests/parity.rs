use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_log_aware_daemon_health::handle;
use serde_json::json;

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn matches_every_python_fixture() {
    let count = check_parity(&testdata(), handle).expect("Python parity cases must match");
    assert!(count >= 60, "expected coverage for every ported rule");
}

#[test]
fn fixtures_cover_every_op() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for op in [
        "daemon_patterns",
        "classify_daemon_line",
        "daemon_line_timestamp",
        "analyze_daemon_health",
    ] {
        assert!(
            cases.iter().any(|case| case.input["op"] == op),
            "no fixture for {op}"
        );
    }
}

#[test]
fn fixtures_cover_listed_boundary_cases() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for name in [
        // The vault test this slice reuses, plus its named siblings.
        "analyze-reconnect-and-downgrade",
        "analyze-json-error-envelope",
        "analyze-json-warn-envelope",
        "analyze-json-agent-stderr-suppressed",
        "analyze-plain-wrn-level",
        "analyze-plain-error-keyword-no-level",
        "analyze-reconnect-below-threshold",
        "analyze-reconnect-loop",
        "analyze-heartbeat-below-noise",
        "analyze-heartbeat-noise",
        "analyze-since-out-of-window",
        "analyze-since-undated-only",
        "analyze-naive-time",
        "analyze-truncated-tail",
        "analyze-running-online-no-findings",
    ] {
        assert!(
            cases.iter().any(|case| case.name == name),
            "no fixture {name}"
        );
    }
}

#[test]
fn stdio_binary_matches_every_python_fixture() {
    let cases = load_parity_cases(&testdata()).expect("all Python parity fixtures must load");
    for case in cases {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-log-aware-daemon-health"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("stdio binary must start");
        serde_json::to_writer(child.stdin.as_mut().expect("stdin is piped"), &case.input)
            .expect("fixture must serialize");
        drop(child.stdin.take());
        let output = child.wait_with_output().expect("stdio binary must finish");
        let expect_error = case.expected.pointer("/error/kind").is_some();
        assert_eq!(
            output.status.code(),
            Some(if expect_error { 2 } else { 0 }),
            "case {}",
            case.name
        );
        let actual: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("binary stdout must be JSON");
        assert_eq!(actual, case.expected, "case {}", case.name);
    }
}

#[test]
fn reused_vault_test_claims_hold() {
    // `test_analyze_daemon_health_reconnect_and_downgrade` asserts these three
    // facts against the same synthetic lines.
    let health = handle(json!({
        "op": "analyze_daemon_health",
        "lines": [
            "2026-07-05T10:00:00Z heartbeat ok",
            "2026-07-05T10:01:00Z reconnect attempt 1",
            "2026-07-05T10:02:00Z reconnect attempt 2",
            "2026-07-05T10:03:00Z warning stale connection",
            "2026-07-05T10:04:00Z error daemon socket closed"
        ],
        "log_bytes_scanned": 215,
        "daemon_status": "stopped",
        "runtime_online": [{ "id": "rt-1", "status": "online" }]
    }))
    .expect("valid request");
    let reconnect = health["log_counts"]["reconnect"].as_i64().unwrap_or(0);
    assert!(reconnect >= 2, "{health}");
    let findings = health["findings"].as_array().expect("findings array");
    assert!(
        findings
            .iter()
            .all(|finding| finding["downgraded"] == json!(false)),
        "{health}"
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding["code"] == json!("daemon_not_running")),
        "{health}"
    );
}

#[test]
fn heartbeat_noise_needs_twenty_quiet_heartbeats() {
    let heartbeats: Vec<String> = (0..20)
        .map(|second| format!("2026-07-05T10:00:{second:02}Z heartbeat ok"))
        .collect();
    let healthy = handle(json!({
        "op": "analyze_daemon_health",
        "lines": heartbeats,
        "log_bytes_scanned": 0,
        "daemon_status": "running",
        "runtime_online": [{ "status": "online" }]
    }))
    .expect("valid request");
    assert_eq!(healthy["heartbeat_noise"], json!(true));
    assert_eq!(healthy["findings"], json!([]));

    let noisy = handle(json!({
        "op": "analyze_daemon_health",
        "lines": [
            "2026-07-05T10:00:00Z heartbeat ok",
            "2026-07-05T10:00:01Z error reading daemon state"
        ],
        "log_bytes_scanned": 0,
        "daemon_status": "running",
        "runtime_online": [{ "status": "online" }]
    }))
    .expect("valid request");
    assert_eq!(noisy["heartbeat_noise"], json!(false));
}

#[test]
fn analyze_returns_no_sample_lines_and_no_false_positive_patterns() {
    let health = handle(json!({
        "op": "analyze_daemon_health",
        "lines": [],
        "log_bytes_scanned": 0
    }))
    .expect("valid request");
    assert_eq!(health["sample_lines"], json!({}));
    assert_eq!(health["false_positive_patterns"], json!([]));
    assert_eq!(health["log_scope"], json!("bounded_tail_unscoped"));
    assert_eq!(health["time_scope_status"], json!("unscoped"));
    assert_eq!(health["daemon_status"], json!("unknown"));
}

#[test]
fn invalid_requests_are_rejected() {
    assert!(handle(json!([])).is_err());
    assert!(handle(json!({"op": "nope"})).is_err());
    assert!(handle(json!({"op": "classify_daemon_line"})).is_err());
    assert!(handle(json!({"op": "classify_daemon_line", "line": 5})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "lines": "not-a-list"})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "text": 7})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "log_bytes_scanned": "many"})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "log_scan_truncated": 1})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "runtime_online": {}})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "warnings": [5]})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "since": "yesterday"})).is_err());
    assert!(handle(json!({"op": "analyze_daemon_health", "until": 5})).is_err());
}

#[test]
fn text_is_split_the_way_python_splits_lines() {
    // No files, no shell: the crate only splits what the request carries.
    let health = handle(json!({
        "op": "analyze_daemon_health",
        "text": "2026-07-05T10:00:00Z heartbeat ok\r\n\r\nheartbeat ok",
        "log_bytes_scanned": 0,
        "daemon_status": "running",
        "runtime_online": [{ "status": "online" }]
    }))
    .expect("valid request");
    assert_eq!(health["log_counts"], json!({ "heartbeat": 2 }));
    // The blank line and the undated heartbeat are undated; only the dated line
    // is scoped, and without bounds every line is still classified.
    assert_eq!(health["undated_line_count"], json!(2));
    assert_eq!(health["scoped_line_count"], json!(1));
}
