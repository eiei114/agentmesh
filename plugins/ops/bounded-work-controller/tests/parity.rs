use std::path::Path;

use agentmesh_ops_kit::{check_parity, ErrorKind};
use serde_json::{json, Value};

#[test]
fn matches_python_parity_fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let count = check_parity(&dir, agentmesh_ops_bounded_work_controller::handle_request)
        .expect("all parity fixtures match Python");
    assert!(count >= 30, "expected the full fixture corpus, got {count}");
}

#[test]
fn malformed_request_shape_is_rejected() {
    let handle = agentmesh_ops_bounded_work_controller::handle_request;
    for request in [
        Value::Null,
        json!({"op": "nope"}),
        json!({"op": "lint"}),
        json!({"op": "check"}),
        json!({"op": "check", "text": 5}),
    ] {
        let error = handle(request).expect_err("invalid request");
        assert_eq!(error.kind, ErrorKind::InvalidRequest);
    }
}

#[test]
fn violation_value_survives_unchanged() {
    let contract = json!({"name": "n", "cache_key": 7, "respect_retry_after": "yes"});
    let out = agentmesh_ops_bounded_work_controller::handle_request(
        json!({"op": "lint", "contract": contract}),
    )
    .expect("lint");
    let find = |code: &str| {
        out.as_array()
            .unwrap()
            .iter()
            .find(|v| v["code"] == code)
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(find("cache_key_missing"), json!(7));
    assert_eq!(find("retry_after_not_respected"), json!("yes"));
    assert_eq!(find("input_cap_unbounded"), Value::Null);
}
