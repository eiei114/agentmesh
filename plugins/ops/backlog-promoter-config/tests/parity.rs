use std::path::Path;

use serde_json::{json, Value};

fn testdata() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

#[test]
fn python_fixtures_match() {
    let cases =
        agentmesh_ops_kit::check_parity(&testdata(), agentmesh_ops_backlog_promoter_config::handle)
            .expect("backlog-promoter-config cases should match Python output");
    assert!(cases >= 150, "expected full loader coverage, got {cases}");
}

fn cases_for(prefix: &str) -> Vec<agentmesh_ops_kit::ParityCase> {
    agentmesh_ops_kit::load_parity_cases(&testdata())
        .expect("fixtures should load")
        .into_iter()
        .filter(|case| case.name.starts_with(prefix))
        .collect()
}

fn config_error_messages() -> Vec<String> {
    agentmesh_ops_kit::load_parity_cases(&testdata())
        .expect("fixtures should load")
        .into_iter()
        .filter(|case| case.expected["ok"] == false)
        .map(|case| {
            case.expected["error"]["message"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn every_forbidden_key_form_has_a_fixture() {
    let messages: Vec<String> = cases_for("")
        .iter()
        .filter_map(|case| {
            case.expected["error"]["message"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    for path in [
        "`token`",
        "`shadow.api_key`",
        "`pins.password`",
        "`items[1].secret`",
        "`matrix[1][0].command`",
        "`hooks[1].shell`",
        "`Authorization`",
        "`API_KEY`",
        "`shadow.my_token_value`",
        "`client_Secret_id`",
        "`canary.PassWordHint`",
        "`bearer`",
        "`apikey`",
        "`multica_token`",
        "`access_token`",
        "`refresh_token`",
        "`private_key`",
        "`paths.install_path`",
        "`paths.cache_path`",
        "`paths.home`",
        "`paths.plugin_path`",
        "`paths.command`",
        "`shell`",
        "`exec`",
        "`a.b.exec`",
        "`zeta_secret`",
        "`shadow.zz_secret`",
        "`alpha.token`",
    ] {
        assert!(
            messages
                .iter()
                .any(|m| m.starts_with(&format!("forbidden config key {path} "))),
            "no forbidden-key fixture for {path}: {messages:?}"
        );
    }
    assert!(
        cases_for("forbidden-not-a-forbidden-key")
            .iter()
            .all(|case| case.expected["ok"] == true),
        "similar-looking keys must not be rejected"
    );
}

#[test]
fn every_config_error_message_has_a_fixture() {
    let messages = config_error_messages();
    for prefix in [
        "unsupported schema_version: ",
        "unsupported authority_mode: ",
        "pins/paths must be tables",
        "pins.current_tag must start with v or agentmesh-",
        "pins.current_commit_sha must be 40-char lowercase hex",
        "unsupported pins.current_target: ",
        "pins.current_release_manifest_sha256 must be 64-char lowercase hex",
        "paths.pin_file is required",
        "app_manifest/pin_file must be relative to agentmesh_root",
        "app_manifest/pin_file must not contain '..'",
        "canary.project_keys must be a list of strings",
        "canary.max_normal_promotions_per_run out of range",
    ] {
        assert!(
            messages.iter().any(|m| m.starts_with(prefix)),
            "no fixture for ConfigError {prefix:?}"
        );
    }
}

#[test]
fn fixtures_cover_defaults_and_promotion_range_edges() {
    let all = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    let max_of = |name: &str| {
        all.iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("missing fixture {name}"))
            .expected["config"]["max_normal_promotions_per_run"]
            .clone()
    };
    assert_eq!(max_of("load-minimal-valid"), json!(1));
    assert_eq!(max_of("canary-max-zero-defaults-to-one"), json!(1));
    assert_eq!(max_of("canary-max-string-zero"), json!(0));
    assert_eq!(max_of("canary-max-twenty"), json!(20));
    for name in [
        "canary-max-twenty-one",
        "canary-max-negative",
        "canary-max-string-huge",
    ] {
        let case = all.iter().find(|case| case.name == name).unwrap();
        assert_eq!(
            case.expected["error"]["message"], "canary.max_normal_promotions_per_run out of range",
            "{name}"
        );
    }
    let minimal = &all
        .iter()
        .find(|case| case.name == "load-minimal-valid")
        .unwrap()
        .expected["config"];
    assert_eq!(minimal["authority_mode"], "python");
    assert_eq!(
        minimal["app_manifest"],
        "/synthetic/agentmesh/apps/backlog-promoter/agentmesh-app.toml"
    );
    assert_eq!(minimal["sidecar_subdir"], ".pi/tmp/agentmesh/sidecars");
    assert_eq!(minimal["snapshot_subdir"], ".pi/tmp/agentmesh/snapshots");
    assert_eq!(minimal["prefer_app_run"], true);
    assert_eq!(minimal["allow_select_snapshot_fallback"], true);
    assert_eq!(minimal["dual_run_enabled"], false);
}

#[test]
fn fixtures_cover_kit_error_shapes() {
    let all = agentmesh_ops_kit::load_parity_cases(&testdata()).expect("fixtures should load");
    let kinds: Vec<&str> = all
        .iter()
        .filter_map(|case| case.expected["error"]["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"invalid_request"));
    assert!(kinds.contains(&"failed"));
}

#[test]
fn rejects_requests_outside_the_input_shape() {
    for request in [
        Value::Null,
        json!([]),
        json!({ "toml_text": "" }),
        json!({ "op": 3 }),
        json!({ "op": "unknown" }),
        json!({ "op": "load_config" }),
        json!({ "op": "load_config", "toml_text": 1 }),
        json!({ "op": "load_config", "toml_text": "", "home": 1 }),
        json!({ "op": "default_config_path" }),
        json!({ "op": "default_config_path", "vault_root": [] }),
    ] {
        let error = agentmesh_ops_backlog_promoter_config::handle(request)
            .expect_err("request should be rejected");
        assert_eq!(error.kind.as_str(), "invalid_request");
    }
}

#[test]
fn malformed_toml_is_a_failed_error() {
    let error = agentmesh_ops_backlog_promoter_config::handle(
        json!({ "op": "load_config", "toml_text": "a = " }),
    )
    .expect_err("malformed TOML fails");
    assert_eq!(error.kind.as_str(), "failed");
}
