//! Parity suite: every expected file is the Python implementation's own output.
//!
//! `testdata/README.md` records the generator command and names the Python
//! tests this slice reuses, plus the synthetic cases the Python tests imply but
//! do not reach.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases, ParityCase};
use agentmesh_ops_repo_identity::{
    canonical_github_url, canonical_repo_slug, equivalent_github_urls, handle, same_repo,
    same_repo_url, RENAMED_REPOS,
};
use serde_json::{json, Value};

const OLD: &str = "eiei114/agentmesh-private";
const NEW: &str = "eiei114/agentmesh";
const HTTPS: &str = "https://github.com/";
const SSH: &str = "git@github.com:";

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
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-repo-identity"))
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
    let count = check_parity(&testdata(), handle).expect("repo-identity cases should match Python");
    assert_eq!(count, cases().len());
    assert!(
        count >= 40,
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
        r#"{"slug":"eiei114/agentmesh"}"#,
        r#"{"op":7,"slug":"eiei114/agentmesh"}"#,
        r#"{"op":"canonical_repo_slug"}"#,
        r#"{"op":"canonical_github_url"}"#,
        r#"{"op":"equivalent_github_urls"}"#,
        r#"{"op":"same_repo","a":"eiei114/agentmesh"}"#,
        r#"{"op":"same_repo_url","b":"https://github.com/eiei114/agentmesh"}"#,
        r#"{"op":"canonicalize_everything","slug":"eiei114/agentmesh"}"#,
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

/// Port of `test_slug`.
#[test]
fn slug() {
    assert_eq!(canonical_repo_slug(OLD), NEW);
    assert_eq!(canonical_repo_slug(NEW), NEW);
    assert_eq!(canonical_repo_slug("EIEI114/AgentMesh-Private"), NEW);
    assert_eq!(canonical_repo_slug("eiei114/other"), "eiei114/other");
    assert_eq!(
        canonical_repo_slug("eiei114/agentmesh-private-x"),
        "eiei114/agentmesh-private-x"
    );
    assert_eq!(
        canonical_repo_slug("someone/agentmesh-private"),
        "someone/agentmesh-private"
    );
}

/// Port of `test_https_forms`.
#[test]
fn https_forms() {
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}")),
        format!("{HTTPS}{NEW}")
    );
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}.git")),
        format!("{HTTPS}{NEW}.git")
    );
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}/")),
        format!("{HTTPS}{NEW}/")
    );
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{NEW}")),
        format!("{HTTPS}{NEW}")
    );
}

/// Port of `test_pr_paths`.
#[test]
fn pr_paths() {
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}/pull/12")),
        format!("{HTTPS}{NEW}/pull/12")
    );
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}/pull/12/files#x")),
        format!("{HTTPS}{NEW}/pull/12/files#x")
    );
}

/// Port of `test_ssh`.
#[test]
fn ssh() {
    assert_eq!(
        canonical_github_url(&format!("{SSH}{OLD}")),
        format!("{SSH}{NEW}")
    );
    assert_eq!(
        canonical_github_url(&format!("{SSH}{OLD}.git")),
        format!("{SSH}{NEW}.git")
    );
}

/// Port of `test_case`.
#[test]
fn case() {
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}EIEI114/AgentMesh-Private/pull/3")),
        format!("{HTTPS}{NEW}/pull/3")
    );
}

/// Port of `test_unknown_unchanged`; the `None` member is the value-level guard.
#[test]
fn unknown_unchanged() {
    for url in [
        format!("{HTTPS}eiei114/other/pull/1"),
        format!("{HTTPS}{OLD}-x"),
        format!("https://example.com/{OLD}"),
        format!("http://github.com/{OLD}"),
        String::new(),
        "not a url".to_owned(),
    ] {
        assert_eq!(canonical_github_url(&url), url);
    }
    assert_eq!(
        agentmesh_ops_repo_identity::canonical_github_url_value(&Value::Null),
        Value::Null
    );
}

/// Port of `test_same`.
#[test]
fn same() {
    assert!(same_repo(OLD, NEW));
    assert!(!same_repo(OLD, "eiei114/other"));
    assert!(same_repo_url(
        &format!("{HTTPS}{OLD}/pull/1"),
        &format!("{HTTPS}{NEW}/pull/1")
    ));
    assert!(!same_repo_url(
        &format!("{HTTPS}{OLD}/pull/1"),
        &format!("{HTTPS}eiei114/other/pull/1")
    ));
    assert!(!same_repo_url(
        &format!("{HTTPS}{OLD}/pull/1"),
        &format!("{HTTPS}{NEW}/pull/2")
    ));
}

/// Port of `test_equivalent_urls`.
#[test]
fn equivalent_urls() {
    let old = format!("{HTTPS}{OLD}/pull/7");
    let new = format!("{HTTPS}{NEW}/pull/7");
    let mut both = vec![old.clone(), new.clone()];
    both.sort();
    assert_eq!(equivalent_github_urls(&new), both);
    assert_eq!(equivalent_github_urls(&old), both);

    let other = format!("{HTTPS}eiei114/other/pull/7");
    assert_eq!(equivalent_github_urls(&other), vec![other]);
}

/// Every URL the `managed-review-delivery` unit tests cover keeps its output.
#[test]
fn managed_review_delivery_urls_stay_identical() {
    for (url, canonical) in [
        (
            format!("{HTTPS}{OLD}/pull/12"),
            format!("{HTTPS}{NEW}/pull/12"),
        ),
        (
            format!("{HTTPS}{OLD}/pull/12.git"),
            format!("{HTTPS}{NEW}/pull/12.git"),
        ),
        (format!("{HTTPS}{OLD}.git"), format!("{HTTPS}{NEW}.git")),
        (
            format!("{SSH}EIEI114/AgentMesh-Private.git"),
            format!("{SSH}{NEW}.git"),
        ),
    ] {
        assert_eq!(canonical_github_url(&url), canonical, "{url}");
        // The canonical form is a fixed point: canonicalizing it again is a
        // no-op, which is what a two-sided comparison relies on.
        assert_eq!(canonical_github_url(&canonical), canonical, "{url}");
    }

    for url in [
        format!("{HTTPS}{NEW}/pull/12"),
        format!("{HTTPS}other/agentmesh-private/pull/12"),
        format!("https://github.com.example/{OLD}/pull/12"),
        format!("{HTTPS}agentmesh-private"),
        format!("{HTTPS}eiei114"),
        String::new(),
    ] {
        assert_eq!(canonical_github_url(&url), url, "{url}");
    }
}

/// The branches the Python tests do not reach, but the code does.
#[test]
fn synthetic_cases_cover_unreached_branches() {
    // A non-string argument is returned unchanged, at the `Value` level.
    for value in [Value::Null, json!(7), json!(true), json!(["x"])] {
        assert_eq!(
            agentmesh_ops_repo_identity::canonical_repo_slug_value(&value),
            value
        );
        assert_eq!(
            agentmesh_ops_repo_identity::canonical_github_url_value(&value),
            value
        );
        assert_eq!(
            agentmesh_ops_repo_identity::equivalent_github_urls_value(&value),
            vec![value.clone()]
        );
    }
    // Python's `==` on the untouched values, so a `null` pair is "the same".
    assert!(agentmesh_ops_repo_identity::same_repo_value(
        &Value::Null,
        &Value::Null
    ));
    assert!(!agentmesh_ops_repo_identity::same_repo_value(
        &Value::Null,
        &json!(NEW)
    ));

    // The remainder keeps a query and a fragment verbatim.
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}/pull/12?diff=split#file-x")),
        format!("{HTTPS}{NEW}/pull/12?diff=split#file-x")
    );
    // The remainder is bare: `/issues` is a path, not part of the name.
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}/issues")),
        format!("{HTTPS}{NEW}/issues")
    );
    // The `.git` spelling is matched case-insensitively and kept as written.
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}.GIT")),
        format!("{HTTPS}{NEW}.GIT")
    );
    // Python's `$` ends the name before a final newline; the newline stays in
    // the remainder, so a URL read from a file without stripping still matches.
    assert_eq!(
        canonical_github_url(&format!("{HTTPS}{OLD}\n")),
        format!("{HTTPS}{NEW}\n")
    );
}

/// `equivalent_github_urls` equals Python's sorted list, not just its members.
#[test]
fn equivalent_urls_are_sorted_like_python() {
    let uppercase = format!("{HTTPS}EIEI114/AgentMesh-Private/pull/7");
    let old = format!("{HTTPS}{OLD}/pull/7");
    let new = format!("{HTTPS}{NEW}/pull/7");
    let list = equivalent_github_urls(&uppercase);
    // Code point order: `E` (0x45) before `e` (0x65), and `-` (0x2D) before
    // `/` (0x2F) after the shared `agentmesh` prefix.
    assert_eq!(list, vec![uppercase, old, new]);
    assert_eq!(json!(list), expected("equivalent-urls-mixed-case"));
}

/// The registry is one lowercase old->current pair, and it is what the ops
/// answer with.
#[test]
fn registry_is_pinned() {
    assert_eq!(RENAMED_REPOS, [(OLD, NEW)]);
    assert_eq!(
        handle(json!({"op": "renamed_repos"})).unwrap(),
        json!({"eiei114/agentmesh-private": "eiei114/agentmesh"})
    );
}

/// No fixture carries a real PR number, an issue key or a vault path.
#[test]
fn fixtures_are_synthetic() {
    for entry in fs::read_dir(testdata()).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".json") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap().to_lowercase();
        for needle in ["dot-", "4_project", "obsidian", "multica-agent-strategy"] {
            assert!(
                !text.contains(needle),
                "{} must stay synthetic: {needle}",
                path.display()
            );
        }
    }
}
