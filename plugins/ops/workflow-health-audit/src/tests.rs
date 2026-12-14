//! Unit tests for the shapes the parity fixtures do not pin down.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use super::*;

fn instant(text: &str) -> EventTime {
    parse_event_dt(Some(text)).expect("test timestamp")
}

fn issue(value: Value) -> Map<String, Value> {
    value.as_object().expect("issue object").clone()
}

#[test]
fn isoformat_utc_omits_a_zero_fraction() {
    assert_eq!(
        isoformat_utc(instant("2026-11-12T15:30:00+09:00")),
        "2026-11-12T06:30:00+00:00"
    );
    assert_eq!(
        isoformat_utc(instant("2026-11-12T06:00:00.000250Z")),
        "2026-11-12T06:00:00.000250+00:00"
    );
}

#[test]
fn parse_dt_reads_a_non_string_as_unreadable() {
    assert!(parse_dt(&json!(null)).is_none());
    assert!(parse_dt(&json!(1_700_000_000)).is_none());
    assert!(parse_dt(&json!("not a timestamp")).is_none());
    assert!(parse_dt(&json!("")).is_none());
}

#[test]
fn dataview_fields_keep_the_first_colon_run() {
    let fields = parse_dataview_fields("a::b::c\nkey :: value\n\nplain line\n");
    assert_eq!(fields.get("a"), Some(&json!("b::c")));
    assert_eq!(fields.get("key"), Some(&json!("value")));
    assert_eq!(fields.len(), 2);
}

#[test]
fn dataview_fields_break_on_every_python_line_boundary() {
    let fields = parse_dataview_fields("a::1\r\nb::2\r\nc::3\u{2028}d::4\u{85}e::5");
    assert_eq!(fields.len(), 5);
    assert_eq!(fields.get("e"), Some(&json!("5")));
}

#[test]
fn dataview_fields_drop_one_leading_byte_order_mark() {
    let fields = parse_dataview_fields("\u{feff}ai_status:: done");
    assert_eq!(fields.get("ai_status"), Some(&json!("done")));
}

#[test]
fn log_smells_report_detail_even_when_the_quotes_hold_no_text() {
    let files = [LogFile {
        path: "controller.err".to_owned(),
        mtime: Some(instant("2026-11-12T06:00:00Z")),
        text: "resolve assignee: no member, agent, or squad found matching \"\" then matching \"A B\"\n"
            .to_owned(),
    }];
    let findings = collect_log_smells(instant("2026-11-11T00:00:00Z"), &files);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["detail"], json!("A B"));
}

#[test]
fn log_smells_without_a_quoted_name_report_unknown_assignee() {
    let files = [LogFile {
        path: "controller.err".to_owned(),
        mtime: Some(instant("2026-11-12T06:00:00Z")),
        text: "resolve assignee failed: no member, agent, or squad found\n".to_owned(),
    }];
    let findings = collect_log_smells(instant("2026-11-11T00:00:00Z"), &files);
    assert_eq!(findings[0]["detail"], json!("unknown assignee"));
}

#[test]
fn a_log_file_whose_mtime_cannot_be_read_is_skipped() {
    let request = json!({
        "op": "collect_log_smells",
        "since": "2026-11-11T00:00:00Z",
        "files": {
            "controller.err": {
                "mtime": "not a timestamp",
                "text": "resolve assignee: no member, agent, or squad found\nmatching \"A B\"\n",
            }
        }
    });
    assert_eq!(handle(request).unwrap(), json!([]));
}

#[test]
fn ci_probe_results_join_a_repository_by_its_lowercase_name() {
    let issues = [issue(json!({
        "status": "in_review",
        "project_id": "p1",
        "metadata": {"pr_url": "https://github.com/eiei114/Example-Repo/pull/7"},
    }))];
    let mut ci = BTreeMap::new();
    ci.insert("eiei114/example-repo".to_owned(), Some(false));
    let findings = review_scope_findings(&issues, &["p1".to_owned()], &ci);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["code"], json!(MANAGED_REPO_WITHOUT_CI_CODE));
    assert_eq!(findings[0]["detail"], json!(["eiei114/example-repo"]));
}

#[test]
fn an_unknown_ci_probe_is_not_a_finding() {
    let issues = [issue(json!({
        "status": "in_review",
        "metadata": {"pr_url": "https://github.com/eiei114/other-repo/pull/1"},
    }))];
    assert!(review_scope_findings(&issues, &[], &BTreeMap::new()).is_empty());
    let mut ci = BTreeMap::new();
    ci.insert("eiei114/other-repo".to_owned(), None);
    assert!(review_scope_findings(&issues, &[], &ci).is_empty());
}

#[test]
fn a_repository_without_a_review_issue_is_never_probed() {
    let issues = [issue(json!({
        "status": "done",
        "metadata": {"pr_url": "https://github.com/eiei114/idle-repo/pull/1"},
    }))];
    let mut ci = BTreeMap::new();
    ci.insert("eiei114/idle-repo".to_owned(), Some(false));
    assert!(review_scope_findings(&issues, &[], &ci).is_empty());
}

#[test]
fn every_project_shape_binds_an_issue() {
    for value in [
        json!({"project": {"id": "p1"}}),
        json!({"project_id": "p1"}),
        json!({"projectId": "p1"}),
        json!({"metadata": {"project_id": "p1"}}),
        json!({"metadata": {"project_key": "k"}}),
        json!({"metadata": "{\"project_key\": \"k\"}"}),
    ] {
        assert!(issue_has_project_binding(&issue(value.clone())), "{value}");
    }
    for value in [
        json!({}),
        json!({"project": {}}),
        json!({"project_id": "", "projectId": null}),
        json!({"metadata": {"project_id": "", "project_key": null}}),
        json!({"issue": {"project_id": "p1"}}),
    ] {
        assert!(!issue_has_project_binding(&issue(value.clone())), "{value}");
    }
}

#[test]
fn a_title_that_is_not_a_string_cannot_match_coderabbit() {
    assert!(!py_str_or_empty(&Value::Null)
        .to_lowercase()
        .contains("coderabbit"));
    assert!(py_str_or_empty(&json!("CodeRabbit: review"))
        .to_lowercase()
        .contains("coderabbit"));
}
