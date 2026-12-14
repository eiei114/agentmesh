use std::path::Path;

use agentmesh_ops_kit::check_parity;
use serde_json::Value;

#[test]
fn matches_python_parity_fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = check_parity(&dir, agentmesh_ops_import_local_issues::handle)
        .expect("all parity fixtures match Python");
    assert!(count >= 70, "expected the full helper corpus");
}

#[test]
fn malformed_request_shape_is_rejected() {
    let error = agentmesh_ops_import_local_issues::handle(Value::Null)
        .expect_err("a non-object request is invalid");
    assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
    let error = agentmesh_ops_import_local_issues::handle(serde_json::json!({}))
        .expect_err("a missing op is invalid");
    assert_eq!(error.kind, agentmesh_ops_kit::ErrorKind::InvalidRequest);
}
