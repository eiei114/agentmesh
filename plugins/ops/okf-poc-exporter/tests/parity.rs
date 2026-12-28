use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

fn handle(request: Value) -> Result<Value, agentmesh_ops_kit::OpsError> {
    agentmesh_ops_okf_poc_exporter::handle(request)
}

#[test]
fn python_fixtures_match() {
    let cases = agentmesh_ops_kit::check_parity(&testdata(), handle)
        .expect("okf-poc-exporter cases should match Python output");
    assert!(cases >= 500, "expected full branch coverage, got {cases}");
}

fn cases() -> Vec<agentmesh_ops_kit::ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load")
}

#[test]
fn fixtures_cover_every_operation() {
    let cases = cases();
    for op in [
        "load_contract",
        "parse_frontmatter",
        "parse_scalar",
        "infer_type",
        "normalize_status",
        "slugify",
        "path_matches",
        "is_excluded",
        "is_allowed",
        "heading_anchor",
        "markdown_rel_link",
        "yaml_quote",
        "yaml_list",
        "note_from_text",
        "convert_wikilinks",
        "plan_bundle",
        "render_exported_note",
        "render_index",
        "render_log",
        "normalize_bundle_file",
        "normalized_bundle_hash",
        "source_is_important_issue",
    ] {
        assert!(
            cases.iter().filter(|case| case.input["op"] == op).count() >= 5,
            "too few fixtures for {op}"
        );
    }
}

#[test]
fn fixtures_cover_every_exporter_error_message() {
    let cases = cases();
    for message in [
        "contract yaml block containing okf_poc_contract was not found",
        "contract allowlist include/exclude globs were not parsed",
        "malformed frontmatter scalar: ",
        "malformed frontmatter in ",
        ": missing closing ---",
        ": indented value without key",
        ": unsupported indented line `",
        ": expected `key: value`, got `",
        ": invalid key `",
        "excluded path rejected: ",
        "path is outside OKF PoC allowlist: ",
        "invalid Decision Record metadata in ",
        "no source notes selected for OKF export",
        "has an empty name",
    ] {
        assert!(
            cases.iter().any(|case| {
                case.expected["error"]["kind"] == "failed"
                    && case.expected["error"]["message"]
                        .as_str()
                        .is_some_and(|text| text.contains(message))
            }),
            "no fixture for error {message}"
        );
    }
}

#[test]
fn every_allowlist_and_classification_branch_has_a_fixture() {
    let cases = cases();
    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };
    for okf_type in [
        "Project",
        "Issue",
        "AgentRun",
        "Decision",
        "Concept",
        "Reference",
        "Playbook",
    ] {
        assert!(
            of_op("infer_type")
                .iter()
                .any(|case| case.expected == json!(okf_type)),
            "no infer_type fixture for {okf_type}"
        );
    }
    for status in ["candidate", "adopted", "draft", "active"] {
        assert!(
            of_op("normalize_status")
                .iter()
                .any(|case| case.expected == json!(status)),
            "no normalize_status fixture for {status}"
        );
    }
    for result in [true, false] {
        assert!(
            of_op("path_matches")
                .iter()
                .any(|case| case.expected == json!(result)),
            "no path_matches fixture for {result}"
        );
        assert!(
            of_op("source_is_important_issue")
                .iter()
                .any(|case| case.expected == json!(result)),
            "no source_is_important_issue fixture for {result}"
        );
    }
    assert!(
        of_op("is_excluded")
            .iter()
            .any(|case| case.expected.is_null()),
        "no is_excluded fixture without a match"
    );
}

#[test]
fn bundle_hash_ignores_only_generated_at() {
    let by_name = |name: &str| -> Value {
        cases()
            .into_iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("missing fixture {name}"))
            .expected
    };
    let first = by_name("plan-repeatability-first");
    let second = by_name("plan-repeatability-second");
    assert_eq!(
        first["normalized_bundle_hash"], second["normalized_bundle_hash"],
        "bundle hash must not depend on generated_at"
    );
    assert_ne!(
        first["files"], second["files"],
        "rendered files carry generated_at"
    );
    assert_eq!(first["files_written"], second["files_written"]);

    let one = by_name("bundle-hash-single-file");
    let other = by_name("bundle-hash-single-file-other-timestamp");
    assert_eq!(one, other);
    let changed = by_name("bundle-hash-other-text-differs");
    let same = by_name("bundle-hash-lf-same-as-crlf");
    assert_ne!(changed, same);
    assert_ne!(
        by_name("bundle-hash-two-files"),
        by_name("bundle-hash-two-files-swapped-contents")
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    let contract = json!({
        "schema_version": "v",
        "include_globs": ["**"],
        "exclude_globs": ["x"],
        "type_vocabulary": [],
        "status_vocabulary": [],
    });
    for request in [
        Value::Null,
        json!([]),
        json!({ "markdown": "x" }),
        json!({ "op": 7 }),
        json!({ "op": "unknown" }),
        json!({ "op": "load_contract" }),
        json!({ "op": "load_contract", "markdown": 3 }),
        json!({ "op": "parse_frontmatter", "text": "x" }),
        json!({ "op": "parse_scalar" }),
        json!({ "op": "infer_type", "rel_path": "a.md" }),
        json!({ "op": "infer_type", "rel_path": "a.md", "frontmatter": [] }),
        json!({ "op": "infer_type", "rel_path": "a.md", "frontmatter": { "tags": 1.5 } }),
        json!({ "op": "normalize_status", "okf_type": 1 }),
        json!({ "op": "normalize_status" }),
        json!({ "op": "slugify" }),
        json!({ "op": "path_matches", "pattern": "a" }),
        json!({ "op": "is_excluded", "rel_path": "a" }),
        json!({ "op": "is_excluded", "contract": {}, "rel_path": "a" }),
        json!({ "op": "markdown_rel_link", "from_output_rel": "a", "to_output_rel": "b", "heading": 1 }),
        json!({ "op": "yaml_list", "items": "x" }),
        json!({ "op": "yaml_list", "items": [], "indent": 1 }),
        json!({ "op": "note_from_text", "contract": contract, "rel_path": "a" }),
        json!({ "op": "convert_wikilinks", "contract": contract, "sources": [{ "rel_path": "a.md", "text": "x" }], "rel_path": "missing.md" }),
        json!({ "op": "convert_wikilinks", "contract": contract, "sources": [{ "rel_path": "a.md" }], "rel_path": "a.md" }),
        json!({ "op": "plan_bundle", "contract": contract, "sources": [] }),
        json!({ "op": "plan_bundle", "contract": contract, "sources": [], "generated_at": "t", "filter_unimportant_issues": "yes" }),
        json!({ "op": "render_exported_note", "note": {}, "generated_at": "t" }),
        json!({ "op": "render_index", "exported": {}, "generated_at": "t", "contract": contract }),
        json!({ "op": "render_log", "exported": [], "generated_at": "t" }),
        json!({ "op": "normalize_bundle_file" }),
        json!({ "op": "normalized_bundle_hash", "files": [] }),
        json!({ "op": "normalized_bundle_hash", "files": { "a": 1 } }),
        json!({ "op": "source_is_important_issue", "note": { "frontmatter": [] , "status": "x" } }),
        json!({ "op": "source_is_important_issue", "note": { "frontmatter": {} } }),
    ] {
        let error = handle(request.clone()).expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request", "{request}");
    }
}

#[test]
fn crate_is_pure() {
    let source = include_str!("../src/lib.rs");
    for forbidden in [
        "std::fs",
        "std::process",
        "std::net",
        "std::env",
        "std::time",
        "SystemTime",
        "Instant",
        "Command::new",
    ] {
        assert!(
            !source.contains(forbidden),
            "lib.rs must not use {forbidden}"
        );
    }
}
