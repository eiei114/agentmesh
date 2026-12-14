use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use agentmesh_ops_kit::{check_parity, load_parity_cases};
use agentmesh_ops_review_thread_common::{handle, handle_json};
use serde_json::Value;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn library_matches_python() {
    assert_eq!(check_parity(&testdata(), handle), Ok(16));
}

#[test]
fn stdio_matches_python() {
    stdio_matches_fixtures(&testdata());
    stdio_matches_fixtures(&testdata().join("raw"));
}

fn stdio_matches_fixtures(dir: &Path) {
    for case in load_parity_cases(dir).unwrap() {
        let input = std::fs::read(dir.join(format!("{}.input.json", case.name))).unwrap();
        assert_eq!(
            handle_json(std::str::from_utf8(&input).unwrap()).unwrap(),
            case.expected,
            "{}",
            case.name
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentmesh-ops-review-thread-common"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", case.name);
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual, case.expected, "{}", case.name);
    }
}
