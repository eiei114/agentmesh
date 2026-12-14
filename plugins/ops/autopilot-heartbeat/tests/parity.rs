use std::path::Path;

use agentmesh_autopilot_heartbeat::handle_request;
use agentmesh_ops_kit::check_parity;

const EXPECTED_CASES: usize = 16;

#[test]
fn library_matches_python() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = check_parity(&dir, handle_request).unwrap();
    assert_eq!(count, EXPECTED_CASES, "fixture pair dropped or added");
}
