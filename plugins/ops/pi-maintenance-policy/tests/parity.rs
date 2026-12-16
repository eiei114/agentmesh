use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases =
        agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_pi_maintenance_policy::handle)
            .expect("pi-maintenance-policy cases should match Python output");
    assert!(cases >= 60, "expected the full fixture matrix, got {cases}");
}

#[test]
fn fixtures_cover_every_operation_and_spelling() {
    let cases = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    let of_op = |op: &str| -> Vec<&agentmesh_ops_kit::ParityCase> {
        cases.iter().filter(|case| case.input["op"] == op).collect()
    };

    let load = of_op("load_policy");
    assert!(load.len() >= 13, "load_policy fixtures missing");
    assert!(load.iter().any(|c| c.expected == json!({})));
    assert!(load
        .iter()
        .any(|c| c.expected["schema_version"] == json!(1.0) && c.expected.is_object()));

    for op in ["in_scope", "new_work_allowed", "weekly_dependabot"] {
        let fixtures = of_op(op);
        assert!(
            fixtures.iter().any(|c| c.expected == Value::Bool(true)),
            "{op}: no true fixture"
        );
        assert!(
            fixtures.iter().any(|c| c.expected == Value::Bool(false)),
            "{op}: no false fixture"
        );
        assert!(
            fixtures.iter().all(|c| c.expected.is_boolean()),
            "{op}: expected values must be bare booleans"
        );
    }

    let new_work = of_op("new_work_allowed");
    for spelling in ["false", "true", "zero", "null", "string-false", "absent"] {
        assert!(
            new_work
                .iter()
                .any(|c| c.name.contains(&format!("new-work-{spelling}"))),
            "no new_work fixture for {spelling}"
        );
    }
    let weekly = of_op("weekly_dependabot");
    for spelling in [
        "enabled-true",
        "enabled-string-true",
        "enabled-one",
        "enabled-null",
        "non-object-list",
        "absent",
    ] {
        assert!(
            weekly
                .iter()
                .any(|c| c.name.contains(&format!("lane-{spelling}"))),
            "no dependabot_weekly fixture for {spelling}"
        );
    }
}

fn run(request: Value) -> Value {
    agentmesh_ops_pi_maintenance_policy::handle(request).expect("request should be accepted")
}

/// Identity, not truthiness: these spellings are all Python-falsy or
/// Python-truthy but must not flip the decision.
#[test]
fn predicates_use_identity_not_truthiness() {
    let key = "pi-sdk-bump";
    for value in [
        json!(0),
        json!(null),
        json!("false"),
        json!([]),
        json!(true),
    ] {
        let policy = json!({"project_key_prefix": "pi-", "new_work": value});
        assert_eq!(
            run(json!({"op": "new_work_allowed", "key": key, "policy": policy})),
            json!(true),
            "new_work {value} must leave new work allowed"
        );
    }
    let off = json!({"project_key_prefix": "pi-", "new_work": false});
    assert_eq!(
        run(json!({"op": "new_work_allowed", "key": key, "policy": off})),
        json!(false)
    );

    for enabled in [json!(1), json!("true"), json!(null), json!([true])] {
        let policy =
            json!({"project_key_prefix": "pi-", "dependabot_weekly": {"enabled": enabled}});
        assert_eq!(
            run(json!({"op": "weekly_dependabot", "key": key, "policy": policy})),
            json!(false),
            "enabled {enabled} must not turn the weekly lane on"
        );
    }
    let on = json!({"project_key_prefix": "pi-", "dependabot_weekly": {"enabled": true}});
    assert_eq!(
        run(json!({"op": "weekly_dependabot", "key": key, "policy": on})),
        json!(true)
    );
}

/// `schema_version` follows Python's `!= 1`: only values equal to 1 pass.
#[test]
fn schema_version_check_stays_exact() {
    for (text, loaded) in [
        (
            r#"{"schema_version": 1, "project_key_prefix": "pi-"}"#,
            true,
        ),
        (
            r#"{"schema_version": 1.0, "project_key_prefix": "pi-"}"#,
            true,
        ),
        (
            r#"{"schema_version": true, "project_key_prefix": "pi-"}"#,
            true,
        ),
        (
            r#"{"schema_version": 2, "project_key_prefix": "pi-"}"#,
            false,
        ),
        (
            r#"{"schema_version": "1", "project_key_prefix": "pi-"}"#,
            false,
        ),
        (
            r#"{"schema_version": null, "project_key_prefix": "pi-"}"#,
            false,
        ),
        (
            r#"{"schema_version": false, "project_key_prefix": "pi-"}"#,
            false,
        ),
        (
            r#"{"schema_version": 1.5, "project_key_prefix": "pi-"}"#,
            false,
        ),
        (
            r#"{"schema_version": [1], "project_key_prefix": "pi-"}"#,
            false,
        ),
        (r#"{"project_key_prefix": "pi-"}"#, false),
        (r#"{"schema_version": 1, "project_key_prefix": 0}"#, false),
    ] {
        let result = run(json!({"op": "load_policy", "text": text}));
        assert_eq!(result != json!({}), loaded, "{text}");
        if loaded {
            assert_eq!(result, serde_json::from_str::<Value>(text).unwrap());
        }
    }
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({"key": "pi-x", "policy": {}}),
        json!({"op": 3}),
        json!({"op": "unknown"}),
        json!({"op": "load_policy"}),
        json!({"op": "load_policy", "text": 5}),
        json!({"op": "in_scope", "key": "pi-x"}),
        json!({"op": "in_scope", "policy": {}}),
        json!({"op": "new_work_allowed", "key": "pi-x", "policy": []}),
        json!({"op": "weekly_dependabot", "key": "pi-x", "policy": "x"}),
    ] {
        let error = agentmesh_ops_pi_maintenance_policy::handle(request)
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}
