//! Parity suite: every expected file is the Python implementation's own output.
//!
//! The cases run through `agentmesh_ops_kit::check_parity` with the same
//! handler `src/main.rs` passes to `run_stdio`. `testdata/README.md` records
//! the generator command and the known differences.

use std::path::{Path, PathBuf};

use agentmesh_ops_kit::{check_parity, load_parity_cases, OpsError};
use serde_json::{json, Value};

/// Prefix of the fail-closed stderr text when runner stdout is not JSON.
const INVALID_JSON_PREFIX: &str = "invalid session inventory JSON: ";

/// Number of `*.input.json` / `*.expected.json` pairs under `testdata/`.
const EXPECTED_CASES: usize = 31;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

/// The text after the invalid JSON prefix is the JSON decoder's own wording
/// (Python and serde differ), so it is replaced by a placeholder before
/// comparing. See `testdata/README.md`.
fn normalize(result: Result<Value, OpsError>) -> Result<Value, OpsError> {
    result.map(|mut value| {
        if let Some(stderr) = value.get("stderr").and_then(Value::as_str) {
            if stderr.starts_with(INVALID_JSON_PREFIX) {
                value["stderr"] = json!(format!("{INVALID_JSON_PREFIX}<decoder detail>"));
            }
        }
        value
    })
}

#[test]
fn library_matches_python() {
    let count = check_parity(&testdata(), |request| {
        normalize(agentmesh_ops_daily_session_inventory::handle(request))
    })
    .unwrap_or_else(|err| panic!("daily-session-inventory cases should match Python:\n{err}"));
    assert_eq!(count, EXPECTED_CASES);
}

#[test]
fn every_fixture_pair_is_loaded() {
    let cases = load_parity_cases(&testdata()).expect("fixtures should load");
    assert_eq!(cases.len(), EXPECTED_CASES);
    assert!(cases.iter().any(|case| case.name.starts_with("args-")));
    assert!(cases.iter().any(|case| case.name.starts_with("decide-")));
}
