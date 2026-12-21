use std::path::Path;

use serde_json::{json, Value};

fn handle(request: Value) -> Result<Value, agentmesh_ops_kit::OpsError> {
    agentmesh_ops_qoder_patch::handle(request)
}

#[test]
fn python_fixtures_match() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let cases = agentmesh_ops_kit::check_parity(&testdata, handle)
        .expect("qoder-patch cases should match Python output");
    assert!(
        cases >= 120,
        "expected coverage for parse, latest and usable_reasons"
    );
}

#[test]
fn fixtures_cover_every_operation_and_branch() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata).expect("fixtures should load");
    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };

    let parsed = of_op("parse");
    assert!(
        parsed.iter().any(|case| case.expected.is_null()),
        "no parse fixture without a marker"
    );
    assert!(parsed.iter().any(|case| case.expected["closed"] == false));
    assert!(parsed.iter().any(|case| case.expected["pushed"] == true));
    assert!(parsed.iter().any(|case| case.expected["pushed"] == false));
    assert!(parsed.iter().any(|case| case.expected["branch"].is_null()));
    assert!(parsed.iter().any(|case| case.expected["patch"] == ""));
    assert!(parsed.iter().any(|case| case.expected["patch"]
        .as_str()
        .is_some_and(|patch| patch.starts_with("diff --git "))));
    assert!(
        parsed.iter().any(|case| case.expected["file_sha256"]
            .as_object()
            .is_some_and(|shas| shas.len() >= 3)),
        "no parse fixture with several FILE_SHA256 entries"
    );
    assert!(
        parsed.iter().any(|case| case.input["text"]
            .as_str()
            .is_some_and(|t| t.contains("\r\n"))),
        "no CRLF parse fixture"
    );

    let latest = of_op("latest");
    assert!(latest.iter().any(|case| case.expected.is_null()));
    assert!(latest
        .iter()
        .any(|case| case.expected["comment_id"] == "c3"));
    assert!(latest
        .iter()
        .any(|case| case.input["comments"][0].get("body").is_some() && case.expected.is_object()));

    // Every reason, and the full ordered combination, is pinned by a fixture.
    let reasons = of_op("usable_reasons");
    for reason in [
        "no_qoder_patch_comment",
        "qoder_result:failure",
        "qoder_result:None",
        "patch_not_closed",
        "empty_patch",
        "not_a_git_diff",
        "missing_base_sha",
    ] {
        assert!(
            reasons.iter().any(|case| case
                .expected
                .as_array()
                .is_some_and(|list| list.iter().any(|item| item == reason))),
            "no usable_reasons fixture for {reason}"
        );
    }
    assert!(
        reasons.iter().any(|case| case.expected == json!([])),
        "no fixture with no reasons"
    );
    assert!(
        reasons.iter().any(|case| case.expected
            == json!([
                "qoder_result:failure",
                "patch_not_closed",
                "empty_patch",
                "missing_base_sha"
            ])),
        "no fixture pinning the reason order"
    );

    let evaluated = of_op("evaluate_latest");
    assert!(evaluated.iter().any(|case| case.expected["usable"] == true));
    assert!(evaluated
        .iter()
        .any(|case| case.expected["usable"] == false));
}

#[test]
fn rules_that_parity_must_notice() {
    let parse =
        |text: &str| handle(json!({"op": "parse", "text": text})).expect("parse request is valid");
    let base = "QODER_RESULT: success\nBASE_SHA: 89abcdef0123456789abcdef0123456789abcdef\n";
    let diff = "diff --git a/x b/x\n+y\n";

    // `pushed` needs a branch and a 40-character lowercase hex head sha.
    let pushed = parse(&format!(
        "{base}BRANCH: b\nHEAD_SHA: 0123456789abcdef0123456789abcdef01234567\nQODER_PATCH_BEGIN\nQODER_PATCH_END\n"
    ));
    assert_eq!(pushed["pushed"], true);
    let upper = parse(&format!(
        "{base}BRANCH: b\nHEAD_SHA: 0123456789ABCDEF0123456789ABCDEF01234567\nQODER_PATCH_BEGIN\nQODER_PATCH_END\n"
    ));
    assert_eq!(upper["pushed"], false);

    // A bare marker is the only gate: text without BEGIN is not a response.
    assert_eq!(parse("QODER_RESULT: success\n"), Value::Null);

    // Reasons: closed, diff marker, result and base sha each flip the outcome.
    let reasons = |response: &Value| {
        handle(json!({"op": "usable_reasons", "parsed": response})).expect("valid request")
    };
    let good = parse(&format!("{base}QODER_PATCH_BEGIN\n{diff}QODER_PATCH_END\n"));
    assert_eq!(reasons(&good), json!([]));
    let unclosed = parse(&format!("{base}QODER_PATCH_BEGIN\n{diff}"));
    assert_eq!(reasons(&unclosed), json!(["patch_not_closed"]));
    let words = parse(&format!(
        "{base}QODER_PATCH_BEGIN\nwords\nQODER_PATCH_END\n"
    ));
    assert_eq!(reasons(&words), json!(["not_a_git_diff"]));
    let failed = parse(&format!(
        "QODER_RESULT: failed\nQODER_PATCH_BEGIN\n{diff}QODER_PATCH_END\n"
    ));
    assert_eq!(
        reasons(&failed),
        json!(["qoder_result:failed", "missing_base_sha"])
    );
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "text": "x" }),
        json!({ "op": 3 }),
        json!({ "op": "unknown" }),
        json!({ "op": "parse" }),
        json!({ "op": "parse", "text": 1 }),
        json!({ "op": "latest" }),
        json!({ "op": "latest", "comments": {} }),
        json!({ "op": "latest", "comments": ["x"] }),
        json!({ "op": "latest", "comments": [{"content": ["x"], "created_at": "1"}] }),
        json!({ "op": "usable_reasons" }),
        json!({ "op": "usable_reasons", "parsed": "x" }),
        json!({ "op": "usable_reasons", "parsed": {"qoder_result": 5} }),
        json!({ "op": "usable_reasons", "parsed": {"patch": 5} }),
        json!({ "op": "evaluate_latest" }),
    ] {
        let error = handle(request).expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}
