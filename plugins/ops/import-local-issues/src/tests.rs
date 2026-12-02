//! Acceptance tests for the ported helpers.
//!
//! Behaviour against the Python implementation is proven by the parity corpus
//! in `testdata/`; these tests pin the composition the importer relies on.

use super::*;
use sha2::{Digest, Sha256};

const DOCUMENT: &str = "---\ntitle: Example\nready_for_multica: true\nblocked_by:\n  - first\n  - second\n---\n# Example\n\n## Acceptance criteria\n- [ ] Result is correct.\n";

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn source_digest(text: &str) -> String {
    let parsed = parse_frontmatter(text).expect("document parses");
    let normalized = normalized_source_for_hash(&parsed.lines, &parsed.body);
    hex_of(Sha256::digest(normalized.as_bytes()).as_slice())
}

fn frontmatter(pairs: &[(&str, Value)]) -> Map<String, Value> {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert((*key).to_owned(), value.clone());
    }
    map
}

fn issue(pairs: &[(&str, Value)]) -> LocalIssue {
    LocalIssue {
        frontmatter: frontmatter(pairs),
        ..LocalIssue::default()
    }
}

/// One issue payload as `issue list --output json` returns it.
fn existing_issue(stored: &Map<String, Value>) -> Map<String, Value> {
    frontmatter(&[("metadata", Value::Object(stored.clone()))])
}

#[test]
fn marker_keys_do_not_change_the_source_digest() {
    let base = source_digest(DOCUMENT);
    let added = source_digest(&DOCUMENT.replace(
        "title: Example\n",
        "title: Example\nmultica_issue: DOT-1\nmultica_issue_id: issue-1\nimported_at: 2026-01-02T03:04:05Z\n",
    ));
    let changed = source_digest(&DOCUMENT.replace(
        "title: Example\n",
        "title: Example\nmultica_issue: DOT-1\nsource_hash: sha256:changed\nimport_status: imported\n",
    ));
    assert_eq!(base, added);
    assert_eq!(base, changed);
}

#[test]
fn body_and_specification_edits_change_the_source_digest() {
    let base = source_digest(DOCUMENT);
    assert_ne!(
        base,
        source_digest(&DOCUMENT.replace("Result is correct", "Result is bounded"))
    );
    assert_ne!(
        base,
        source_digest(&DOCUMENT.replace("title: Example", "title: Other"))
    );
    assert_ne!(
        base,
        source_digest(&DOCUMENT.replace("  - second\n", "  - third\n"))
    );
}

#[test]
fn marker_lines_are_dropped_and_appended_in_the_fixed_order() {
    let parsed = parse_frontmatter(DOCUMENT).expect("document parses");
    let markers = frontmatter(&[
        ("multica_issue", json!("DOT-2")),
        ("source_hash", json!("sha256:new")),
    ]);
    assert_eq!(
        serialize_frontmatter(&parsed.lines, &markers),
        "---\ntitle: Example\nready_for_multica: true\nblocked_by:\n  - first\n  - second\nmultica_issue: DOT-2\nsource_hash: sha256:new\n---\n"
    );
    let already_marked = parse_frontmatter(
        "---\ntitle: Example\nmultica_issue: DOT-1\nimport_status: imported\n---\nbody\n",
    )
    .expect("document parses");
    assert_eq!(
        serialize_frontmatter(&already_marked.lines, &frontmatter(&[])),
        "---\ntitle: Example\n---\n"
    );
}

#[test]
fn validate_issue_returns_early_for_ready_and_status() {
    let ready_issue = issue(&[("project_key", json!("example"))]);
    assert_eq!(
        validate_issue(&ready_issue, "example"),
        vec!["ready_for_multica is not true"]
    );
    let status_issue = issue(&[
        ("project_key", json!("example")),
        ("ready_for_multica", json!(true)),
        ("status", json!("done")),
        ("issue_type", json!("BUG")),
    ]);
    assert_eq!(
        validate_issue(&status_issue, "example"),
        vec!["status is not ready or blocked"]
    );
}

#[test]
fn validate_issue_reports_version_bump_pairings() {
    let mut pairs = vec![
        ("project_key", json!("example")),
        ("ready_for_multica", json!(true)),
        ("status", json!("ready")),
        ("issue_type", json!("AFK")),
        ("version_bump_required", json!(true)),
        ("version_bump_type", json!("none")),
    ];
    let bump = issue(&pairs);
    assert!(validate_issue(&bump, "example")
        .contains(&"version_bump_required true requires patch, minor, or major".to_owned()));
    pairs[4].1 = json!(false);
    pairs[5].1 = json!("patch");
    let unpaired = issue(&pairs);
    assert!(validate_issue(&unpaired, "example")
        .contains(&"version_bump_required false requires version_bump_type: none".to_owned()));
    pairs[4].1 = json!(false);
    pairs[5].1 = json!("none");
    let valid = issue(&pairs);
    assert!(!validate_issue(&valid, "example")
        .iter()
        .any(|error| error.starts_with("version_bump")));
}

#[test]
fn partial_import_keeps_a_full_issue_from_counting_as_partial() {
    let marked = issue(&[("multica_issue", json!("DOT-1"))]);
    let unmarked = issue(&[("multica_issue", json!(""))]);
    let metadata = frontmatter(&[
        ("source_kind", json!("local_markdown_issue")),
        ("source_path", json!("issues/example.md")),
    ]);
    assert!(partial_import(&Map::new(), &unmarked, &metadata));
    assert!(partial_import(&Map::new(), &marked, &metadata));
    let mut stored = frontmatter(&[("source_kind", json!("local_markdown_issue"))]);
    assert!(partial_import(&existing_issue(&stored), &marked, &metadata));
    stored.insert("source_path".to_owned(), json!("issues/example.md"));
    assert!(!partial_import(
        &existing_issue(&stored),
        &marked,
        &metadata
    ));
    let mut full = Map::new();
    for index in 0..50 {
        full.insert(format!("native_{index}"), json!("value"));
    }
    assert!(!partial_import(&existing_issue(&full), &marked, &metadata));
}

#[test]
fn dependency_aliases_keep_order_and_drop_duplicates() {
    assert_eq!(
        dependency_aliases(&json!("4_Project/Example/Issues/a.md")),
        vec![
            "4_Project/Example/Issues/a.md",
            "a",
            "4_Project/Example/Issues/a",
        ]
    );
    assert_eq!(
        dependency_aliases(&json!(r"issues\sub\a.md")),
        vec![r"issues\sub\a.md", "issues/sub/a.md", "a", "issues/sub/a"]
    );
    assert_eq!(dependency_aliases(&json!("a.md")), vec!["a.md", "a"]);
    assert_eq!(
        dependency_aliases(&json!("issues/foo")),
        vec!["issues/foo", "foo"]
    );
    assert!(dependency_aliases(&json!("  ")).is_empty());
}

#[test]
fn issue_metadata_null_hash_becomes_the_string_null() {
    let built = issue_metadata(&LocalIssue::default(), &[], &[], None);
    assert_eq!(built.get("task_spec_hash"), Some(&json!("null")));
    let built = issue_metadata(&LocalIssue::default(), &[], &[], Some(""));
    assert_eq!(built.get("task_spec_hash"), Some(&json!("null")));
    let built = issue_metadata(&LocalIssue::default(), &[], &[], Some("abc"));
    assert_eq!(built.get("task_spec_hash"), Some(&json!("abc")));
    assert_eq!(built.get("dedupe_key"), Some(&json!("None:")));
}

#[test]
fn metadata_value_matches_python_spelling() {
    assert_eq!(metadata_value(&json!(true)), "true");
    assert_eq!(metadata_value(&json!(7)), "7");
    assert_eq!(metadata_value(&json!(["a", "b"])), "[\"a\", \"b\"]");
    assert_eq!(metadata_value(&json!({"a": 2})), "{\"a\": 2}");
    assert_eq!(metadata_value(&Value::Null), "None");
    assert_eq!(metadata_value(&json!("plain")), "plain");
}

#[test]
fn python_string_helpers_match_the_runtime() {
    assert_eq!(
        py_splitlines("a\nb\r\nc\rd\u{2028}e"),
        vec!["a", "b", "c", "d", "e"]
    );
    assert_eq!(py_splitlines("a\n"), vec!["a"]);
    assert_eq!(py_splitlines("a\n\n"), vec!["a", ""]);
    assert_eq!(py_splitlines(""), Vec::<&str>::new());
    assert_eq!(py_strip("\u{1c} x \u{3000}"), "x");
    assert_eq!(py_stem("issues/x."), "x");
    assert_eq!(py_stem("issues/.."), "..");
    assert_eq!(py_stem("issues/.md"), ".md");
}

#[test]
fn parse_scalar_covers_every_branch() {
    assert_eq!(parse_scalar("[]"), json!([]));
    assert_eq!(parse_scalar("TRUE"), json!(true));
    assert_eq!(parse_scalar("false"), json!(false));
    assert_eq!(parse_scalar("-007"), json!(-7));
    assert_eq!(parse_scalar("12.5"), json!("12.5"));
    assert_eq!(parse_scalar("'single'"), json!("single"));
    assert_eq!(parse_scalar("\""), json!(""));
    assert_eq!(parse_scalar("  spaced  "), json!("spaced"));
}
