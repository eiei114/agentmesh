use std::path::Path;

#[test]
fn python_parity() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    agentmesh_ops_kit::check_parity(&fixtures, agentmesh_ops_blocked_protection::handle)
        .expect("blocked protection classification matches Python");
}

#[test]
fn missing_id_is_invalid_request_with_exit_2() {
    let request =
        r#"{"op":"fingerprint","issue":{"title":"x"},"dependencies":[],"runs":[],"prs":[]}"#;
    let (document, code) =
        agentmesh_ops_kit::respond(request, agentmesh_ops_blocked_protection::handle);
    assert_eq!(code, 2);
    assert_eq!(document["error"]["kind"], "invalid_request");
    assert!(document.get("fingerprint").is_none());
}

#[test]
fn bare_issue_and_protected_reason_op_agree() {
    let issue = serde_json::json!({"status": "open"});
    let bare = agentmesh_ops_blocked_protection::handle(issue.clone()).unwrap();
    let op = agentmesh_ops_blocked_protection::handle(
        serde_json::json!({"op": "protected_reason", "issue": issue}),
    )
    .unwrap();
    assert_eq!(bare, serde_json::json!("not_blocked"));
    assert_eq!(bare, op);
}
