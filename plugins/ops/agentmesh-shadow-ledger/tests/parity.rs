//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python
//! tests this slice reuses, plus the one case that belongs to the apply script
//! and the precedence crate rather than here.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_agentmesh_shadow_ledger::{
    AGENTMESH_EVENT_KINDS, FORBIDDEN_EVENT_KEY_NEEDLES, SHADOW_SKIPPED_EVENT_KIND,
};
use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use serde_json::{json, Value};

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

fn input(name: &str) -> Value {
    let path = testdata().join(format!("{name}.input.json"));
    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-agentmesh-shadow-ledger"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), agentmesh_ops_agentmesh_shadow_ledger::handle)
        .expect("shadow-ledger cases should match Python output");
    assert_eq!(count, cases().len());
    assert!(count >= 14, "expected the builder and guard cases");
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        // A refused event is the guard's own answer: exit 2 with the error
        // document on stdout and its message on stderr.
        let refused = case.expected.get("error").is_some();
        let code = if refused { 2 } else { 0 };
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}: {output:?}",
            case.name
        );
        assert_eq!(output.stderr.is_empty(), !refused, "{}", case.name);
        assert!(output.stdout.ends_with(b"\n"), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}

#[test]
fn binary_rejects_a_malformed_request_with_exit_two() {
    for text in [
        "not json",
        r#"{"op":"unknown"}"#,
        r#"{"op":"build_agentmesh_shadow_event","precedence":{},"cfg_tag":"t","cfg_commit":"c","cfg_target":"x","release_manifest_sha256":"m"}"#,
        r#"{"op":"build_agentmesh_shadow_event","now_jst":"2026-12-04T12:00:00+09:00","precedence":[],"cfg_tag":"t","cfg_commit":"c","cfg_target":"x","release_manifest_sha256":"m","shadow":null}"#,
        r#"{"op":"build_agentmesh_shadow_event","now_jst":"2026-12-04T12:00:00+09:00","precedence":{},"cfg_tag":"t","cfg_commit":"c","cfg_target":"x","release_manifest_sha256":"m","shadow":[]}"#,
        r#"{"op":"validate_ledger_event","event":[]}"#,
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

/// Port of `test_event_kinds_cover_plan_codes`, plus the exact ten members.
#[test]
fn event_kinds_are_pinned() {
    let case = expected("event-kinds-cover-plan-codes");
    let kinds = case["event_kinds"].as_array().unwrap();
    assert_eq!(kinds.len(), 10);
    let mut registry: Vec<&str> = AGENTMESH_EVENT_KINDS.to_vec();
    registry.sort_unstable();
    assert_eq!(
        kinds,
        &registry.iter().map(|k| json!(k)).collect::<Vec<_>>()
    );

    for required in [
        "agentmesh_shadow_match",
        "agentmesh_shadow_mismatch",
        "agentmesh_snapshot_identity_mismatch",
        "agentmesh_selector_failed",
        "agentmesh_fallback_taken",
        "agentmesh_canary_mismatch_fallback",
        "agentmesh_artifact_invalid",
        "agentmesh_python_selector_failed",
        SHADOW_SKIPPED_EVENT_KIND,
        "agentmesh_ledger_write_failed",
    ] {
        assert!(
            kinds.iter().any(|kind| kind == required),
            "missing event kind {required}"
        );
    }
}

/// Port of the builder assertions in `test_append_secret_free_event_to_tmp_ledger`.
#[test]
fn builder_event_is_the_python_event() {
    let case = expected("append-secret-free-event-builder-only");
    assert_eq!(case["event_type"], json!("agentmesh_shadow_observation"));
    assert_eq!(case["event_kind"], json!("agentmesh_selector_failed"));
    assert_eq!(case["apply_authority"], json!("python"));
    assert_eq!(case["result_type"], json!("shadow_degraded"));
    assert_eq!(
        case["shadow_error_class"],
        json!("agentmesh_selector_failed")
    );
    assert_eq!(case["apply_both_forbidden"], json!(true));
    assert!(
        !case.to_string().to_lowercase().contains("token"),
        "the built event must never carry a token-like key"
    );

    // The guard accepts exactly this event, unchanged.
    let accepted = expected("validate-accepts-built-event");
    assert_eq!(accepted, case);
    for needle in FORBIDDEN_EVENT_KEY_NEEDLES {
        assert!(
            !case.to_string().contains(&format!("\"{needle}")),
            "the builder must not emit a {needle} key"
        );
    }
}

/// `feedback_note` is what the weekly summary and the verifier read, so its
/// spelling is pinned as an exact string.
#[test]
fn feedback_note_is_pinned() {
    let case = expected("append-secret-free-event-builder-only");
    assert_eq!(
        case["feedback_note"],
        json!(
            "agentmesh shadow event_kind=agentmesh_selector_failed authority=python \
             apply_authority=python failure_code=agentmesh_selector_failed fallback_taken=True"
        )
    );
    assert_eq!(
        case["feedback_code"],
        json!("backlog_promoter_agentmesh_selector_failed")
    );

    // An absent authority renders as Python's `None`, a null failure code as
    // `none`, and a falsy `fallback_taken` as `False`.
    let case = expected("feedback-note-none-authority");
    assert_eq!(
        case["feedback_note"],
        json!(
            "agentmesh shadow event_kind=agentmesh_shadow_skipped authority=None \
             apply_authority=None failure_code=none fallback_taken=False"
        )
    );
}

/// No fixture invents `ts`: the request supplies it and the event returns it.
#[test]
fn ts_is_supplied_by_the_caller() {
    let mut checked = 0;
    for case in cases() {
        if case.input["op"] != "build_agentmesh_shadow_event" {
            continue;
        }
        let supplied = case.input["now_jst"]
            .as_str()
            .unwrap_or_else(|| panic!("{} must supply now_jst", case.name));
        assert_eq!(case.expected["ts"], json!(supplied), "{}", case.name);
        checked += 1;
    }
    assert!(checked >= 8, "expected every builder fixture to supply ts");
}

/// The guard refuses an unknown kind and any token-like key, in Python's order,
/// and returns the event it would append otherwise.
#[test]
fn guard_refuses_and_passes() {
    let accepts = expected("validate-accepts-built-event");
    assert_eq!(accepts["event_kind"], json!("agentmesh_selector_failed"));

    for (name, message) in [
        (
            "validate-refuses-token-key",
            "refusing ledger key `api_token`",
        ),
        (
            "validate-refuses-sidecar-body-key",
            "refusing ledger key `sidecar_body`",
        ),
        (
            "validate-refuses-uppercase-token-key",
            "refusing ledger key `Auth_Token`",
        ),
        (
            "validate-refuses-unknown-event-kind",
            "unknown agentmesh event_kind: agentmesh_not_a_plan_code",
        ),
    ] {
        let case = expected(name);
        assert_eq!(
            case.pointer("/error/kind"),
            Some(&json!("invalid_request")),
            "{name}"
        );
        assert_eq!(
            case.pointer("/error/message"),
            Some(&json!(message)),
            "{name}"
        );
        let request = input(name);
        assert_eq!(request["op"], json!("validate_ledger_event"), "{name}");
    }
}

/// The branches the Python tests do not reach, but the code does.
#[test]
fn synthetic_cases_cover_unreached_branches() {
    // An event kind outside the registry falls back instead of erroring.
    let case = expected("unknown-event-kind-falls-back");
    assert_eq!(case["event_kind"], json!(SHADOW_SKIPPED_EVENT_KIND));
    assert_eq!(
        case["feedback_code"],
        json!("backlog_promoter_agentmesh_shadow_skipped")
    );

    // Python's `list("AM-201")` splits the string into characters; the same
    // projection happens for both candidate-key fields.
    let case = expected("python-candidate-keys-bare-string");
    assert_eq!(
        case["python_candidate_keys"],
        json!(["A", "M", "-", "2", "0", "1"])
    );
    assert_eq!(
        case["agentmesh_candidate_keys"],
        json!(["A", "M", "-", "2", "0", "2"])
    );

    // A shadow error without a failure code writes no `shadow_error_class`.
    let case = expected("shadow-error-without-failure-code");
    assert_eq!(case["shadow_ok"], json!(false));
    assert!(case.get("shadow_error_class").is_none());

    // `failure_code: ""` is not `None`, so the result is degraded; `bool()`
    // coercion keeps Python's truthiness for the three flags.
    let case = expected("bool-coercions");
    assert_eq!(case["result_type"], json!("shadow_degraded"));
    assert_eq!(case["failure_code"], json!(""));
    assert_eq!(case["fallback_taken"], json!(true));
    assert_eq!(case["compare_skipped"], json!(true));
    assert_eq!(case["allow_apply"], json!(false));
    assert!(case.get("shadow_error_class").is_none());

    // `None` skips the whole shadow block; `{}` emits it with null fields.
    let case = expected("defaults-applied");
    for key in ["shadow_backend", "shadow_latency_ms", "shadow_ok"] {
        assert!(case.get(key).is_none(), "{key} must be absent");
    }
    assert_eq!(case["controller"], json!("backlog-promoter"));
    assert_eq!(case["run_source"], json!("autopilot"));
    assert_eq!(case["project_key"], json!("vault"));

    let case = expected("shadow-empty-object-emits-block");
    assert_eq!(case["shadow_backend"], Value::Null);
    assert_eq!(case["shadow_latency_ms"], Value::Null);
    assert_eq!(case["shadow_ok"], json!(false));
}

/// Pass-through values keep their own spelling and only the keys the contract
/// names are copied out of the precedence document.
#[test]
fn pass_through_keys_are_verbatim_and_bounded() {
    let request = input("nonempty-toolchain-and-previous-tag");
    let case = expected("nonempty-toolchain-and-previous-tag");

    for (field, source) in [
        ("toolchain_tag", "cfg_tag"),
        ("toolchain_commit_sha", "cfg_commit"),
        ("toolchain_target", "cfg_target"),
        ("release_manifest_sha256", "release_manifest_sha256"),
    ] {
        assert_eq!(case[field], request[source], "{field}");
        assert!(
            case[field].as_str().is_some_and(|value| !value.is_empty()),
            "{field} must keep a non-empty value"
        );
    }
    assert_eq!(case["python_candidate_keys"], json!(["AM-201", "AM-202"]));

    // The promoter config fields the ledger does not own never leak in, in any
    // key order of the precedence document.
    assert!(case.get("previous_tag").is_none());
    assert!(case.get("toolchain").is_none());
    assert!(request["precedence"].get("previous_tag").is_some());
    assert!(request["precedence"].get("toolchain").is_some());
}
