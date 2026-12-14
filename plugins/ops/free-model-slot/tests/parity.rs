use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use agentmesh_ops_free_model_slot::{
    handle, EXHAUSTION_TTL_SECONDS, FREE_RUNTIME, MAC_IOS_FREE_RUNTIME, SPREAD,
};
use agentmesh_ops_kit::{check_parity, EXIT_INVALID_REQUEST};
use serde_json::{json, Value};

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    assert_eq!(check_parity(&testdata, handle).expect("Python parity"), 85);
}

fn invoke(input: &[u8]) -> (u8, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-free-model-slot"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stdio binary");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    let code = output.status.code().unwrap().try_into().unwrap();
    (code, serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn stdio_preserves_adjacent_float_gate_and_quality_values() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    for name in [
        "passing-v1-float-below-one",
        "passing-v2-float-below-one",
        "winners-v2-adjacent-quality",
    ] {
        let input = std::fs::read(testdata.join(format!("{name}.input.json"))).unwrap();
        let expected = std::fs::read(testdata.join(format!("{name}.expected.json"))).unwrap();
        let expected = serde_json::from_slice(&expected).unwrap();
        assert_eq!(invoke(&input), (0, expected), "{name}");
    }
}

#[test]
fn stdio_returns_one_result_or_one_error() {
    let (code, result) = invoke(include_bytes!("../testdata/winners-v2.input.json"));
    let expected: Value =
        serde_json::from_str(include_str!("../testdata/winners-v2.expected.json")).unwrap();
    assert_eq!((code, result), (0, expected));

    for input in [
        br#"{"op":"winners"} {"op":"winners"}"#.as_slice(),
        br#"{"op":"winners","models":false}"#,
        br#"{"op":"assignment"}"#,
        br#"{"op":"assignment","slot":{"agents":[]},"ranking":{"models":[]},"exclude":"x"}"#,
        br#"{"op":"assignment","slot":[],"ranking":{"models":[]}}"#,
        br#"{"op":"active_exhausted","state":{}}"#,
        br#"{"op":"active_exhausted","state":{},"now":"2026-11-17T14:00:00"}"#,
        br#"{"op":"active_exhausted","state":{"exhausted_models":[]},"now":"2026-11-17T14:00:00+00:00"}"#,
        br#"{"op":"free_profile","model":3}"#,
        br#"{"op":"free_runtime_id","agent":[]}"#,
    ] {
        let (code, result) = invoke(input);
        assert_eq!(code, EXIT_INVALID_REQUEST, "{}", String::from_utf8_lossy(input));
        assert_eq!(result["error"]["kind"], json!("invalid_request"));
    }
}

#[test]
fn planning_operations_answer_over_stdio() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    for name in [
        "assignment-spread-and-core",
        "assignment-luna-pinned",
        "assignment-ios-restores-luna",
        "free-profile-mac-ios",
        "active-exhausted-mixed",
    ] {
        let input = std::fs::read(testdata.join(format!("{name}.input.json"))).unwrap();
        let expected = std::fs::read(testdata.join(format!("{name}.expected.json"))).unwrap();
        let expected = serde_json::from_slice(&expected).unwrap();
        assert_eq!(invoke(&input), (0, expected), "{name}");
    }
}

#[test]
fn spread_and_exhaustion_ttl_match_python() {
    // free_model_slot.SPREAD and free_model_slot.EXHAUSTION_TTL.
    assert_eq!(SPREAD, 8);
    assert_eq!(EXHAUSTION_TTL_SECONDS, 86_400);
    assert_eq!(FREE_RUNTIME, "88eb84fe-5f4f-458c-ae60-db4d82af877a");
    assert_eq!(MAC_IOS_FREE_RUNTIME, "98c9b053-6be0-4fe5-823d-0d5e05b268fc");
}

#[test]
fn python_named_cases_are_covered() {
    // The cases adapted from test-free-model-slot.py; losing one is a gap.
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    for name in [
        // test_assignment_spread_and_core
        "assignment-spread-and-core",
        "assignment-spread-cap",
        // test_ios_assignment_and_luna_fallback_never_leave_mac
        "assignment-ios-free-runtime",
        "assignment-ios-restores-luna",
        // test_luna_pinned_tier_never_moves_to_free_model
        "assignment-luna-pinned",
        // test_no_winner_restores_exact_luna
        "assignment-no-winner-restores-luna",
        // test_exhausted_model_is_avoided_and_expires_after_ttl
        "active-exhausted-mixed",
        "active-exhausted-boundary-ttl",
        // test_model_exhaustion_moves_every_agent_on_that_model_at_once
        "assignment-exhaustion-moves-whole-model",
    ] {
        assert!(
            testdata.join(format!("{name}.expected.json")).is_file(),
            "{name}"
        );
    }
}
