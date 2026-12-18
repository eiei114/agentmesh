#[path = "../build_support/docs_coverage.rs"]
mod docs_coverage;

use docs_coverage::check_docs_coverage;
use std::fs;
use std::path::PathBuf;

fn temp_tree(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "agentmesh-docs-coverage-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("docs/adr")).unwrap();
    fs::write(root.join("docs/a.md"), "a").unwrap();
    fs::write(root.join("docs/b.md"), "b").unwrap();
    fs::write(root.join("docs/adr/nested.md"), "n").unwrap();
    fs::write(root.join("docs/repair-x.md"), "r").unwrap();
    fs::write(root.join("docs/agentmesh-docs.toml"), "t").unwrap();
    root
}

#[test]
fn uncatalogued_document_fails_naming_the_file() {
    let root = temp_tree("missing");
    let err = check_docs_coverage(&root.join("docs"), &["docs/a.md"], &[]).unwrap_err();
    assert!(err.contains("docs/b.md"), "{err}");
    assert!(!err.contains("nested.md"), "{err}");
    assert!(!err.contains("repair-x.md"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn catalogued_or_excluded_documents_pass() {
    let root = temp_tree("ok");
    check_docs_coverage(
        &root.join("docs"),
        &["docs/a.md"],
        &[("docs/b.md", "historical record")],
    )
    .unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn exclusion_needs_reason_and_existing_uncatalogued_file() {
    let root = temp_tree("bad-exclusion");
    let docs = root.join("docs");
    let err = check_docs_coverage(&docs, &["docs/a.md"], &[("docs/b.md", " ")]).unwrap_err();
    assert!(err.contains("empty reason"), "{err}");
    let err = check_docs_coverage(&docs, &["docs/a.md", "docs/b.md"], &[("docs/b.md", "why")])
        .unwrap_err();
    assert!(err.contains("both catalogued and excluded"), "{err}");
    let err = check_docs_coverage(
        &docs,
        &["docs/a.md", "docs/b.md"],
        &[("docs/gone.md", "why")],
    )
    .unwrap_err();
    assert!(err.contains("does not exist"), "{err}");
    let _ = fs::remove_dir_all(root);
}
