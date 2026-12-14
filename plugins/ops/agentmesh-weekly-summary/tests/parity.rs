//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python tests
//! this slice reuses, the CLI/verifier cases that stay out of scope, and the
//! synthetic cases the Python tests do not reach.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_agentmesh_weekly_summary::{handle, render_weekly_markdown, QUALIFICATION_NOTE};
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

fn expected_markdown(name: &str) -> String {
    let path = testdata().join(format!("{name}.expected.md"));
    fs::read_to_string(&path).unwrap()
}

fn stdio(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-agentmesh-weekly-summary"))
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
    let count = check_parity(&testdata(), agentmesh_ops_agentmesh_weekly_summary::handle)
        .expect("weekly-summary cases should match Python output");
    assert_eq!(count, cases().len());
    assert!(count >= 20, "expected the aggregate and renderer cases");
}

#[test]
fn binary_matches_python() {
    for case in cases() {
        let output = stdio(&serde_json::to_vec(&case.input).unwrap());
        assert!(output.status.success(), "{}: {output:?}", case.name);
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
        r#"{"op":"unknown"}"#,
        r#"{"op":"iso_week_id","day":"2026-02-30"}"#,
        r#"{"op":"summarize_events"}"#,
        r#"{"op":"summarize_events","events":{},"authority_mode":"python","current_tag":"v"}"#,
        r##"{"op":"render_weekly_markdown","summary":"#}"##,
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

/// `render_weekly_markdown` is an exact string, so its fixture is the rendered
/// text itself: one `.expected.md` per branch, compared byte for byte.
#[test]
fn renderer_text_matches_python_byte_for_byte() {
    let mut checked = 0_usize;
    for case in cases() {
        let path = testdata().join(format!("{}.expected.md", case.name));
        if !path.exists() {
            continue;
        }
        let wanted = expected_markdown(&case.name);
        assert!(!wanted.is_empty(), "{}", case.name);
        let rendered = if case.input["op"] == "render_weekly_markdown" {
            let actual = handle(case.input.clone()).expect("render request should succeed");
            actual.as_str().expect("render returns a string").to_owned()
        } else {
            render_weekly_markdown(&case.expected)
        };
        assert_eq!(rendered, wanted, "{}", case.name);
        checked += 1;
    }
    assert_eq!(
        checked, 11,
        "expected one markdown fixture per renderer branch"
    );

    let entries = fs::read_dir(testdata()).unwrap();
    for entry in entries {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".expected.md") {
            assert!(
                cases().iter().any(|case| case.name == stem),
                "{stem}.expected.md has no case"
            );
        }
    }
}

/// Port of the summary cases from `test_agentmesh_weekly_exit_verifier.py`.
#[test]
fn reused_python_test_assertions() {
    // test_fixtures_do_not_qualify_gate
    let case = expected("fixtures-do-not-qualify-gate");
    assert_eq!(case["run_count"], json!(0));
    assert_eq!(case["gate_shadow_evidence"]["qualified"], json!(false));

    // test_live_counts_and_thresholds
    let case = expected("live-counts-and-thresholds");
    assert_eq!(case["run_count"], json!(2));
    assert_eq!(case["mismatch_count"], json!(1));
    let gate = &case["gate_shadow_evidence"];
    assert_eq!(gate["qualified"], json!(false));
    assert_eq!(gate["thresholds"]["min_live_shadow_runs"], json!(100));
    let markdown = expected_markdown("live-counts-and-thresholds");
    assert!(markdown.contains("Shadow evidence gate"));
    assert!(markdown.contains("qualified: **False**"));

    // test_gate_evidence_is_scoped_to_current_pin
    let case = expected("gate-evidence-is-scoped-to-current-pin");
    assert_eq!(case["run_count"], json!(2));
    let gate = &case["gate_shadow_evidence"];
    assert_eq!(
        gate["evidence_scope"]["toolchain_tag"],
        json!("v0.2.0-dev.2")
    );
    assert_eq!(gate["observed"]["live_shadow_runs"], json!(1));
    assert_eq!(gate["observed"]["unexplained_mismatches"], json!(0));
    assert_eq!(case["mismatch_count"], json!(1));
}

/// The branches the Python tests do not reach, but the code does.
#[test]
fn synthetic_cases_cover_the_branches_python_does_not() {
    // `synthetic: true` on an autopilot run is excluded only by `live_only`.
    let case = expected("synthetic-autopilot-event-excluded-by-live-only");
    assert_eq!(case["run_count"], json!(1));
    assert_eq!(
        case["event_kind_counts"]["agentmesh_shadow_match"],
        json!(1)
    );

    // One latency sample short-circuits; it does not interpolate.
    let case = expected("single-latency-sample-percentile");
    assert_eq!(case["latency_ms"]["p50"], json!(7.0));
    assert_eq!(case["latency_ms"]["p95"], json!(7.0));
    assert_eq!(case["latency_ms"]["samples"], json!(1));

    // Every event carries a different tag: the gate scope is empty.
    let case = expected("gate-scope-empty-when-tags-differ");
    let gate = &case["gate_shadow_evidence"];
    assert_eq!(gate["evidence_scope"]["event_count"], json!(0));
    assert_eq!(gate["evidence_scope"]["active_days"], json!([]));
    assert_eq!(gate["observed"]["p95_latency_ms"], json!(null));
    assert_eq!(gate["checks"]["p95_latency_ms"], json!(false));
    assert_eq!(gate["qualified"], json!(false));

    // An unparseable or absent ts counts as a run but never as a day.
    let case = expected("unparseable-ts-dropped");
    assert_eq!(case["run_count"], json!(4));
    assert_eq!(case["active_days"], json!(["2026-12-01"]));

    // A null week_id applies no week filter.
    let no_filter = expected("null-week-id-applies-no-week-filter");
    assert_eq!(no_filter["week_id"], json!(null));
    assert_eq!(no_filter["run_count"], json!(2));

    // Python`s other falsy week_id is the empty string: it also applies no
    // filter, and the summary echoes it as written instead of as null.
    let empty_week = expected("empty-string-week-id-applies-no-week-filter");
    assert_eq!(empty_week["week_id"], json!(""));
    assert_eq!(empty_week["run_count"], json!(2));
    assert_eq!(
        empty_week["active_days"],
        json!(["2026-11-30", "2026-12-07"])
    );

    let filtered = expected("week-filter-drops-other-weeks");
    assert_eq!(filtered["week_id"], json!("2026-W49"));
    assert_eq!(filtered["run_count"], json!(1));

    // The timestamp forms `datetime.fromisoformat` accepts: a written 24:00
    // rolls into the next day, and a week date resolves inside its ISO week.
    let forms = expected("timestamp-forms-parsed-like-python");
    assert_eq!(forms["run_count"], json!(9));
    assert_eq!(
        forms["active_days"],
        json!([
            "2026-12-01",
            "2026-12-02",
            "2026-12-03",
            "2026-12-04",
            "2026-12-05",
            "2026-12-07",
            "2026-12-09",
            "2026-12-10"
        ])
    );
    let forms_scoped = expected("timestamp-forms-scope-the-week-like-python");
    assert_eq!(forms_scoped["week_id"], json!("2026-W49"));
    assert_eq!(forms_scoped["run_count"], json!(1));
    assert_eq!(forms_scoped["active_days"], json!(["2026-12-06"]));
}

/// Float spelling matches Python: `1` and `1.0` differ in `check_parity`, so a
/// rate that is an integer must still be a float.
#[test]
fn float_spelling_matches_python() {
    let case = expected("float-spelling-success-rate-one");
    assert!(case["success_rate"].is_f64(), "{}", case["success_rate"]);
    assert!(case["parity_rate"].is_f64(), "{}", case["parity_rate"]);
    assert_eq!(case["success_rate"], json!(1.0));
    assert_eq!(case["latency_ms"]["p50"], json!(12.0));

    let case = expected("float-spelling-empty-rates-null");
    assert_eq!(case["success_rate"], json!(null));
    assert_eq!(case["parity_rate"], json!(null));
    assert_eq!(case["latency_ms"]["p50"], json!(null));

    let case = expected("float-spelling-interpolated-percentile");
    assert_eq!(case["latency_ms"]["p50"], json!(15.0));
    assert_eq!(case["latency_ms"]["p95"], json!(19.5));

    let case = expected("float-spelling-parity-rate-one-third");
    assert_eq!(case["parity_rate"], json!(0.333_333_333_333_333_3));

    // A 17-digit latency keeps the value Python reads, which needs
    // `float_roundtrip` on serde_json: without it a per-package build parses
    // one ulp off and both the JSON number and the rendered text change.
    let case = expected("float-roundtrip-seventeen-digit-latency");
    assert_eq!(case["latency_ms"]["p50"], json!(0.115_384_615_384_615_39));
    assert_eq!(case["latency_ms"]["p95"], json!(0.115_384_615_384_615_39));
}

/// The gate never marks completion from fixture data, and the note the owner
/// reads is preserved verbatim.
#[test]
fn gate_note_is_verbatim_and_fixtures_never_qualify() {
    assert!(QUALIFICATION_NOTE.starts_with("Never mark time/evidence gates complete"));
    for case in cases() {
        if case.input["op"] != "summarize_events" {
            continue;
        }
        let gate = &case.expected["gate_shadow_evidence"];
        assert_eq!(
            gate["qualification_note"],
            json!(QUALIFICATION_NOTE),
            "{}",
            case.name
        );
    }

    let fixtures_only = expected("fixtures-do-not-qualify-gate");
    assert_eq!(
        fixtures_only["gate_shadow_evidence"]["qualified"],
        json!(false)
    );
}

/// The renderer branches: `(none)` placeholders, a qualified gate, and a
/// gate-scoped run whose p95 sample is absent.
#[test]
fn renderer_covers_placeholders_and_the_qualified_branch() {
    let empty = expected_markdown("float-spelling-empty-rates-null");
    assert_eq!(empty.matches("- (none)").count(), 2, "{empty}");
    assert!(
        empty.contains("- latency p50/p95 ms: None / None"),
        "{empty}"
    );
    assert!(empty.contains("- previous_tag: `(none)`"), "{empty}");

    let qualified = expected_markdown("render-qualified-gate");
    assert!(qualified.contains("- qualified: **True**"), "{qualified}");
    assert!(
        qualified.contains("| calendar_days | 7 | >= 7 | True |"),
        "{qualified}"
    );
    assert!(
        qualified.contains("| p95_latency_ms | 114.0 | <= 2000 | True |"),
        "{qualified}"
    );

    let absent = expected_markdown("gate-latency-absent-fails-p95-check");
    assert!(
        absent.contains("| p95_latency_ms | None | <= 2000 | False |"),
        "{absent}"
    );
    assert!(absent.contains("qualified: **False**"), "{absent}");
}
