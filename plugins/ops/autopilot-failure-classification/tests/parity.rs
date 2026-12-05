//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python
//! tests this slice reuses, plus the synthetic cases the Python tests imply but
//! do not reach.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_autopilot_failure_classification::{
    analyze_session_progress, build_failure_feedback_event, classify_failure_code, handle,
    issue_blocked_evidence, message_has_progress, run_failure_evidence, summarize_stderr,
    FeedbackEventRequest, ObserveRequest, SessionProgress,
};
use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use serde_json::{json, Map, Value};

const STDERR_EXTENSION_LOAD: &str = "Extension path does not exist: synthetic/extensions/agent-bundle-loader.ts\nUnknown option: --agent-bundle\n";
const STDERR_PROVIDER_AUTH: &str =
    "HTTP 401 Unauthorized: invalid API key for provider authentication\n";
const STDERR_PROVIDER_CAPACITY: &str =
    "HTTP 429 Too Many Requests: provider quota exceeded for model lane\n";
const STDERR_RUNTIME_OFFLINE: &str =
    "daemon offline: could not connect to the daemon; no runtimes online\n";
const STDERR_WATCHDOG_IDLE: &str = concat!(
    "idle watchdog terminated run after assigned-but-idle threshold\n",
    "MULTICA_HEARTBEAT {\"controller\":\"fixture-controller\",\"detail\":\"synthetic phase start\",",
    "\"event\":\"phase_start\",\"phase\":\"fixture_collect\",\"ts\":\"2026-07-12T00:00:00Z\"}\n"
);
const STDERR_EXIT_STATUS_1: &str = "pi exited with error: exit status 1\n";

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn cases() -> Vec<ParityCase> {
    load_parity_cases(&testdata()).expect("fixtures should load")
}

fn expected(name: &str) -> Value {
    let path = testdata().join(format!("{name}.expected.json"));
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!(
        "CARGO_BIN_EXE_agentmesh-ops-autopilot-failure-classification"
    ))
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

#[test]
fn library_matches_python() {
    let count =
        check_parity(&testdata(), handle).expect("failure-classification cases should match");
    assert_eq!(count, cases().len());
    assert!(
        count >= 50,
        "expected every Python test group plus synthetics"
    );
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert_eq!(output.status.code(), Some(0), "{}: {output:?}", case.name);
        assert!(output.stderr.is_empty(), "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_a_malformed_request_with_exit_two() {
    for text in [
        "not json",
        "[]",
        r#"{"text":"x"}"#,
        r#"{"op":7,"text":"x"}"#,
        r#"{"op":"summarize_stderr"}"#,
        r#"{"op":"extract_exit_code"}"#,
        r#"{"op":"analyze_everything","text":"x"}"#,
        r#"{"op":"build_failure_feedback_event","controller":"x","ts":"t"}"#,
        r#"{"op":"observe_autopilot_failure","run":{"error":["not","text"]}}"#,
        r#"{"op":"build_failure_feedback_event","observation":{"failure_code":"unknown_failure"},"controller":"x","ts":""}"#,
    ] {
        let output = stdio(text.as_bytes());
        assert_eq!(output.status.code(), Some(2), "{text}: {output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            document.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{text}"
        );
    }
}

/// Port of `test_summarize_stderr_collapses_and_truncates`.
#[test]
fn summarize_stderr_collapses_and_truncates() {
    assert_eq!(
        summarize_stderr("line one\n\nline two\n", 20),
        "line one line two"
    );
    assert!(summarize_stderr(&"x".repeat(300), 240).ends_with('…'));
    assert_eq!(summarize_stderr("", 240), "");
    // Only the collapse is a limit; the record's own truncation is separate.
    assert_eq!(
        summarize_stderr("  alpha \r\n\r\n beta\r\n", 240),
        "alpha beta"
    );
}

/// Port of `test_extract_exit_code_from_common_shapes`.
#[test]
fn extract_exit_code_from_common_shapes() {
    assert_eq!(
        agentmesh_ops_autopilot_failure_classification::extract_exit_code(
            &["pi exited with error: exit status 1"],
            None
        ),
        Some(1)
    );
    assert_eq!(
        agentmesh_ops_autopilot_failure_classification::extract_exit_code(
            &["bridge terminated (exit 1)"],
            None
        ),
        Some(1)
    );
    assert_eq!(
        agentmesh_ops_autopilot_failure_classification::extract_exit_code(&[""], None),
        None
    );
    assert_eq!(
        agentmesh_ops_autopilot_failure_classification::extract_exit_code(&[], Some(&json!(2))),
        Some(2)
    );
    // An explicit value Python cannot cast falls through to the patterns.
    assert_eq!(
        agentmesh_ops_autopilot_failure_classification::extract_exit_code(
            &["exited with code 7"],
            Some(&json!("two"))
        ),
        Some(7)
    );
}

/// Port of `test_analyze_session_progress_init_only_and_progress`.
#[test]
fn analyze_session_progress_init_only_and_progress() {
    let init_text = fs::read_to_string(testdata().join("session-init-only.jsonl")).unwrap();
    let init_only = analyze_session_progress(Some("session-init-only.jsonl"), Some(&init_text))
        .expect("init-only session");
    assert!(init_only.init_only);
    assert_eq!(
        init_only.model_provider.as_deref(),
        Some("fixture-provider")
    );
    assert_eq!(init_only.model_name.as_deref(), Some("fixture-model-spark"));
    assert!(!init_only.has_user_progress);
    assert!(!init_only.has_assistant_progress);

    let progress_text = fs::read_to_string(testdata().join("session-with-progress.jsonl")).unwrap();
    let progressed =
        analyze_session_progress(Some("session-with-progress.jsonl"), Some(&progress_text))
            .expect("session with progress");
    assert!(!progressed.init_only);
    assert!(progressed.has_user_progress);
    assert!(progressed.has_assistant_progress);

    // A missing text is Python's missing file; no path is Python's missing path.
    let missing = analyze_session_progress(Some("synthetic-missing-session.jsonl"), None).unwrap();
    assert_eq!(missing.warning.as_deref(), Some("session_file_missing"));
    let absent = analyze_session_progress(None, None).unwrap();
    assert_eq!(absent.warning.as_deref(), Some("session_path_missing"));
    assert_eq!(absent.session_file, None);
}

/// Port of `test_classify_provider_capacity`.
#[test]
fn classify_provider_capacity() {
    assert_eq!(
        classify_failure_code(STDERR_PROVIDER_CAPACITY, None, None).unwrap(),
        "provider_capacity"
    );
}

/// Port of `test_classify_provider_auth`.
#[test]
fn classify_provider_auth() {
    assert_eq!(
        classify_failure_code(STDERR_PROVIDER_AUTH, None, None).unwrap(),
        "provider_auth"
    );
}

/// Port of `test_classify_extension_load`.
#[test]
fn classify_extension_load() {
    assert_eq!(
        classify_failure_code(STDERR_EXTENSION_LOAD, None, None).unwrap(),
        "extension_load"
    );
}

/// Port of `test_classify_runtime_offline`.
#[test]
fn classify_runtime_offline() {
    assert_eq!(
        classify_failure_code(STDERR_RUNTIME_OFFLINE, None, None).unwrap(),
        "runtime_offline"
    );
}

/// Port of `test_classify_watchdog_idle`.
#[test]
fn classify_watchdog_idle() {
    assert_eq!(
        classify_failure_code(STDERR_WATCHDOG_IDLE, None, None).unwrap(),
        "watchdog_idle"
    );
}

/// Port of `test_classify_issue_blocked_from_issue_status`.
#[test]
fn classify_issue_blocked_from_issue_status() {
    let issue = object(json!({
        "status": "blocked",
        "title": "Needs human",
        "description": "body",
    }));
    assert_eq!(
        classify_failure_code("", Some(&issue), None).unwrap(),
        "issue_blocked"
    );
    assert!(issue_blocked_evidence(Some(&issue), "").unwrap());
}

/// Port of `test_classify_pi_boot_from_init_only_session`.
#[test]
fn classify_pi_boot_from_init_only_session() {
    let session_text = fs::read_to_string(testdata().join("session-init-only.jsonl")).unwrap();
    let observation = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(
        &ObserveRequest {
            run: Some(object(json!({
                "id": "run-1",
                "status": "failed",
                "runtime_id": "runtime-1",
                "agent_id": "agent-1",
                "error": STDERR_EXIT_STATUS_1,
            }))),
            session_path: Some("session-init-only.jsonl".to_owned()),
            session_text: Some(session_text),
            ..ObserveRequest::default()
        },
    )
    .unwrap();
    assert_eq!(observation.failure_code, "pi_boot");
    assert_eq!(observation.exit_code, Some(1));
    assert_eq!(
        observation.model_provider.as_deref(),
        Some("fixture-provider")
    );
    assert_eq!(observation.run_id.as_deref(), Some("run-1"));
    assert_eq!(observation.session_progress["init_only"], json!(true));
}

/// Port of `test_classify_unknown_for_empty_stderr_without_session`.
#[test]
fn classify_unknown_for_empty_stderr_without_session() {
    let observation = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(
        &ObserveRequest {
            run: Some(object(
                json!({"id": "run-2", "status": "failed", "error": ""}),
            )),
            stderr: Some("\n".to_owned()),
            ..ObserveRequest::default()
        },
    )
    .unwrap();
    assert_eq!(observation.failure_code, "unknown_failure");
    assert_eq!(observation.stderr_summary, "");
}

/// Port of `test_build_failure_feedback_event_is_compact`.
#[test]
fn build_failure_feedback_event_is_compact() {
    let session_text = fs::read_to_string(testdata().join("session-init-only.jsonl")).unwrap();
    let observation = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(
        &ObserveRequest {
            run: Some(object(json!({
                "id": "run-3",
                "status": "failed",
                "runtime_id": "runtime-3",
                "error": STDERR_EXTENSION_LOAD,
            }))),
            session_path: Some("session-init-only.jsonl".to_owned()),
            session_text: Some(session_text),
            ..ObserveRequest::default()
        },
    )
    .unwrap();
    let event = build_failure_feedback_event(&FeedbackEventRequest {
        observation,
        controller: "todo-runner".to_owned(),
        project_key: "fixture-project".to_owned(),
        run_source: "autopilot".to_owned(),
        issue_key: Some("FIX-842".to_owned()),
        ts: "2026-07-12T00:00:00+09:00".to_owned(),
    })
    .expect("the ts is supplied");
    assert_eq!(event["event_type"], json!("run_finished"));
    assert_eq!(event["failure_code"], json!("extension_load"));
    assert_eq!(event["controller"], json!("todo-runner"));
    assert_eq!(event["issue_key"], json!("FIX-842"));
    assert!(event.get("stderr_summary").is_some());
    assert!(event.get("session_progress").is_some());
    // The compact schema never carries the transcript itself.
    for forbidden in ["message", "content", "transcript"] {
        assert!(event.get(forbidden).is_none(), "{forbidden}");
    }
}

/// Port of `test_malformed_stderr_still_classifies_with_session_evidence`.
#[test]
fn malformed_stderr_still_classifies_with_session_evidence() {
    let session_text = fs::read_to_string(testdata().join("session-init-only.jsonl")).unwrap();
    let observation = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(
        &ObserveRequest {
            run: Some(object(json!({
                "id": "run-4",
                "status": "failed",
                "error": "!!! not json !!!",
            }))),
            stderr: Some("{broken".to_owned()),
            session_path: Some("session-init-only.jsonl".to_owned()),
            session_text: Some(session_text),
            ..ObserveRequest::default()
        },
    )
    .unwrap();
    assert_eq!(observation.failure_code, "pi_boot");
    assert_eq!(
        observation.session_progress["malformed_line_count"],
        json!(0)
    );
}

/// Non-ASCII evidence is walked by character, the way Python's `re` walks it:
/// a byte position inside a multi-byte character is never a match position, so
/// the matcher returns the code Python returns instead of aborting on a slice.
/// These are the shapes a truncated `stderr_summary` (which always ends in `…`)
/// carries into the evidence text.
#[test]
fn non_ascii_evidence_classifies_like_python() {
    for (evidence, expected_code) in [
        ("watchdog 失敗", "unknown_failure"),
        ("watchdog …", "unknown_failure"),
        ("duplicate →", "unknown_failure"),
        ("watchdog が terminated した", "watchdog_idle"),
        ("unknown option:\u{3000}--agent-bundle", "extension_load"),
        ("未処理: blocked（人間確認）", "issue_blocked"),
        ("\"blocked\" 表示", "issue_blocked"),
    ] {
        assert_eq!(
            classify_failure_code(evidence, None, None).unwrap(),
            expected_code,
            "{evidence}"
        );
    }
    assert!(issue_blocked_evidence(None, "打ち切り: blocked").unwrap());
    assert!(!issue_blocked_evidence(None, "停止中… 再開できません").unwrap());
    assert_eq!(
        summarize_stderr("エラーが発生しました\n\n詳細: 認証に失敗しました\n", 10),
        "エラーが発生しまし…"
    );
}

/// The classification order is the contract: one assertion per boundary.
#[test]
fn classification_order_is_pinned() {
    let blocked = object(json!({"status": "blocked"}));
    assert_eq!(
        classify_failure_code(STDERR_WATCHDOG_IDLE, Some(&blocked), None).unwrap(),
        "issue_blocked"
    );
    assert_eq!(
        classify_failure_code(
            &format!("{STDERR_WATCHDOG_IDLE}{STDERR_RUNTIME_OFFLINE}"),
            None,
            None
        )
        .unwrap(),
        "watchdog_idle"
    );
    assert_eq!(
        classify_failure_code(
            &format!("{STDERR_RUNTIME_OFFLINE}{STDERR_EXTENSION_LOAD}"),
            None,
            None
        )
        .unwrap(),
        "runtime_offline"
    );
    assert_eq!(
        classify_failure_code(
            &format!("{STDERR_EXTENSION_LOAD}{STDERR_PROVIDER_AUTH}"),
            None,
            None
        )
        .unwrap(),
        "extension_load"
    );
    assert_eq!(
        classify_failure_code(
            &format!("{STDERR_PROVIDER_AUTH}{STDERR_PROVIDER_CAPACITY}"),
            None,
            None
        )
        .unwrap(),
        "provider_auth"
    );
    assert_eq!(
        classify_failure_code(STDERR_PROVIDER_CAPACITY, None, None).unwrap(),
        "provider_capacity"
    );
    assert_eq!(
        classify_failure_code("", None, Some(&json!({"init_only": true}))).unwrap(),
        "pi_boot"
    );
    assert_eq!(
        classify_failure_code(
            STDERR_EXTENSION_LOAD,
            None,
            Some(&json!({"init_only": true}))
        )
        .unwrap(),
        "extension_load"
    );
    assert_eq!(
        classify_failure_code("", None, None).unwrap(),
        "unknown_failure"
    );
}

/// `_message_has_progress`: the user, assistant and tool-result rules.
#[test]
fn message_has_progress_rules() {
    for (message, expected_value) in [
        (json!({"role": "user", "content": "hello"}), true),
        (json!({"role": "user", "content": "   "}), false),
        (json!({"role": "user", "content": [{"type": "text"}]}), true),
        (
            json!({"role": "assistant", "usage": {"totalTokens": 1}}),
            true,
        ),
        (
            json!({"role": "assistant", "toolCalls": [{"name": "read"}]}),
            true,
        ),
        (
            json!({"role": "assistant", "tool_calls": [{"name": "read"}]}),
            true,
        ),
        (json!({"role": "toolResult"}), true),
        (json!({"role": "system", "content": "ignored"}), false),
        (json!({}), false),
    ] {
        assert_eq!(
            message_has_progress(&object(message.clone())).unwrap(),
            expected_value,
            "{message}"
        );
    }
}

/// `run_failure_evidence` joins `error`, stderr and output, skipping blanks.
#[test]
fn run_failure_evidence_composition() {
    let (combined, error, stderr) = run_failure_evidence(Some(&object(json!({
        "error": " boom ",
        "result": {"stderr": " err ", "output": " out "},
    }))))
    .unwrap();
    assert_eq!(combined, "boom\nerr\nout");
    assert_eq!(error, "boom");
    assert_eq!(stderr, "err");

    let (combined, error, stderr) = run_failure_evidence(Some(&object(json!({
        "result": {"output": " out "},
    }))))
    .unwrap();
    assert_eq!(combined, "out");
    assert_eq!(error, "");
    assert_eq!(stderr, "out");
}

/// A watchdog observation needs the caller's clock instead of the system one.
#[test]
fn watchdog_branch_requires_now() {
    let request = ObserveRequest {
        run: Some(object(json!({"id": "run-5", "status": "failed"}))),
        stderr: Some(STDERR_WATCHDOG_IDLE.to_owned()),
        ..ObserveRequest::default()
    };
    let error = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(&request)
        .unwrap_err();
    assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);

    let with_clock = agentmesh_ops_autopilot_failure_classification::observe_autopilot_failure(
        &ObserveRequest {
            now: Some("2026-07-12T01:00:00Z".to_owned()),
            ..request
        },
    )
    .unwrap();
    assert_eq!(with_clock.failure_code, "watchdog_idle");
    assert_eq!(with_clock.watchdog_detail["watchdog_state"], json!("idle"));
    assert_eq!(with_clock.watchdog_detail["elapsed_seconds"], json!(3600.0));
}

/// Every `session_text` fixture is the bytes the Python run read from its file.
#[test]
fn session_text_matches_the_python_input_file() {
    for case in cases() {
        let Some(path) = case.input.get("session_path").and_then(Value::as_str) else {
            continue;
        };
        let Some(text) = case.input.get("session_text").and_then(Value::as_str) else {
            continue;
        };
        let file = testdata().join(path);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            text,
            "{} must inline {path}",
            case.name
        );
    }
}

/// The warnings the port reproduces without touching the filesystem.
#[test]
fn session_progress_warnings() -> Result<(), Box<dyn std::error::Error>> {
    let absent: SessionProgress = analyze_session_progress(None, Some("{}"))?;
    assert_eq!(absent.warning.as_deref(), Some("session_path_missing"));
    let missing = analyze_session_progress(Some("synthetic-missing-session.jsonl"), None)?;
    assert_eq!(missing.warning.as_deref(), Some("session_file_missing"));
    assert_eq!(missing.to_value(), expected("analyze-session-missing-file"));
    Ok(())
}

/// No fixture carries a real issue key, agent name, vault path or payload.
#[test]
fn fixtures_are_synthetic() {
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.to_string_lossy().to_string();
        if !(name.ends_with(".json") || name.ends_with(".jsonl")) {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap().to_lowercase();
        for needle in [
            "dot-",
            "4_project",
            "obsidian",
            "multica-agent-strategy",
            "c:\\\\users",
            "openai-codex",
        ] {
            assert!(
                !text.contains(needle),
                "{} must stay synthetic: {needle}",
                path.display()
            );
        }
    }
}
