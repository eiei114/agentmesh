//! Offline classification of already-loaded npm manifests and v3 lockfiles.

mod decimal;
mod wire;

use std::cmp::Ordering;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Value};
use wire::{Number, Object, Value as Input};

pub const GROUPS: [&str; 3] = ["dependencies", "devDependencies", "optionalDependencies"];
pub const SDK_NAMES: [&str; 4] = [
    "@earendil-works/pi-coding-agent",
    "@earendil-works/pi-agent-core",
    "@earendil-works/pi-ai",
    "@earendil-works/pi-tui",
];

/// Return the range prefix and three normalized decimal components. Compare
/// components by digit count, then lexically, rather than imposing a u64 limit.
pub fn version(value: &Value) -> Result<(&str, [String; 3]), &'static str> {
    version_text(value.as_str())
}

fn version_text(text: Option<&str>) -> Result<(&str, [String; 3]), &'static str> {
    const INVALID: &str = "unsupported_version_range";
    let text = text.ok_or(INVALID)?;
    let (prefix, body) = if text.starts_with(['^', '~']) {
        text.split_at(1)
    } else {
        ("", text)
    };
    let mut parts = body.split('.');
    let mut components = [String::new(), String::new(), String::new()];
    for output in &mut components {
        let part = parts.next().ok_or(INVALID)?;
        if part == "0" {
            output.push('0');
            continue;
        }
        if !matches!(part.as_bytes().first(), Some(b'1'..=b'9')) {
            return Err(INVALID);
        }
        for digit in part.chars() {
            output.push(decimal::ascii_digit(digit).ok_or(INVALID)?);
        }
        // Default Python integer string conversion limit.
        if output.len() > 4300 {
            return Err(INVALID);
        }
    }
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok((prefix, components))
}

fn compare_versions(a: &[String; 3], b: &[String; 3]) -> Ordering {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
        .find(|order| !order.is_eq())
        .unwrap_or(Ordering::Equal)
}

fn dependency_update(
    group: &str,
    name: &str,
    old: &Input<'_>,
    new: &Input<'_>,
) -> Result<Option<Value>, &'static str> {
    if old.equal(new) {
        return Ok(None);
    }
    if SDK_NAMES.contains(&name) {
        return Err("pi_sdk_owned_by_template_wave");
    }
    let (old, new) = (old.as_str(), new.as_str());
    let (prefix, a) = version_text(old)?;
    let (new_prefix, b) = version_text(new)?;
    if prefix != new_prefix || !compare_versions(&b, &a).is_gt() || a[0] != b[0] {
        return Err("major_downgrade_or_range_change");
    }
    if a[0] == "0" && (a[1] == "0" || a[1] != b[1]) {
        return Err("pre_one_breaking_risk");
    }
    Ok(Some(
        json!({"group": group, "package": name, "from": old, "to": new}),
    ))
}

fn manifest_updates(before: &Input<'_>, after: &Input<'_>) -> Result<Vec<Value>, &'static str> {
    let (Some(before), Some(after)) = (before.as_object(), after.as_object()) else {
        return Err("manifest_schema_invalid");
    };
    if !before.equal_except(after, &GROUPS) {
        return Err("non_dependency_manifest_change");
    }
    let mut updates = Vec::new();
    let empty = Input::Object(Object::default());
    for group in GROUPS {
        let old = before.get(group).unwrap_or(&empty);
        let new = after.get(group).unwrap_or(&empty);
        let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else {
            return Err("dependency_added_or_removed");
        };
        if !old.same_keys(new) {
            return Err("dependency_added_or_removed");
        }
        for (name, value) in old.iter() {
            if let Some(update) = dependency_update(group, name, value, new.get(name).unwrap())? {
                updates.push(update);
            }
        }
    }
    Ok(updates)
}

fn valid_name_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

fn validate_resolution(entry: &Object<'_>, name: &str, leaf: &str) -> Result<(), &'static str> {
    let version = entry
        .get("version")
        .and_then(Input::as_str)
        .ok_or("unsupported_version_range")?;
    let expected = format!("https://registry.npmjs.org/{name}/-/{leaf}-{version}.tgz");
    if entry.get("resolved").and_then(Input::as_str) != Some(expected.as_str()) {
        return Err("lock_tarball_not_canonical_npm_registry");
    }
    let Some(encoded) = entry
        .get("integrity")
        .and_then(Input::as_str)
        .and_then(|s| s.strip_prefix("sha512-"))
    else {
        return Err("lock_integrity_missing");
    };
    // Exactly 64 decoded bytes require 86 standard base64 digits plus `==`.
    // Python's validate=True does not require the unused low bits to be zero.
    if !encoded.strip_suffix("==").is_some_and(|digits| {
        digits.len() == 86
            && digits
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
    }) {
        return Err("lock_integrity_invalid");
    }
    Ok(())
}

fn lock_updates(before: &Input<'_>, after: &Input<'_>) -> Result<Vec<Value>, &'static str> {
    const SCHEMA: &str = "unsupported_npm_lock_schema";
    let before = before.as_object().ok_or(SCHEMA)?;
    let after = after.as_object().ok_or(SCHEMA)?;
    let is_v3 = |root: &Object<'_>| {
        root.get("lockfileVersion")
            .is_some_and(|v| v.equal(&Input::Number(Number::Integer("3"))))
    };
    if !is_v3(before) || !is_v3(after) {
        return Err(SCHEMA);
    }
    let old = before
        .get("packages")
        .and_then(Input::as_object)
        .ok_or(SCHEMA)?;
    let new = after
        .get("packages")
        .and_then(Input::as_object)
        .ok_or(SCHEMA)?;
    if !before.equal_except(after, &["packages"]) {
        return Err("lock_root_metadata_changed");
    }
    if !old.same_keys(new) {
        return Err("lock_dependency_graph_changed");
    }
    let mut updates = Vec::new();
    for (path, a) in old.iter() {
        let b = new.get(path).unwrap();
        if a.equal(b) {
            continue;
        }
        let (Some(old_entry), Some(new_entry)) = (a.as_object(), b.as_object()) else {
            return Err("lock_workspace_metadata_changed");
        };
        let Some((_, name)) = path.rsplit_once("node_modules/") else {
            for mut update in manifest_updates(a, b)? {
                update["path"] = json!(path);
                updates.push(update);
            }
            continue;
        };
        let leaf = if let Some(scoped) = name.strip_prefix('@') {
            let (scope, leaf) = scoped.split_once('/').ok_or("lock_package_name_invalid")?;
            if !valid_name_part(scope) {
                return Err("lock_package_name_invalid");
            }
            leaf
        } else {
            name
        };
        if !valid_name_part(leaf) {
            return Err("lock_package_name_invalid");
        }
        let update = dependency_update(
            "resolved_lock",
            name,
            old_entry.get("version").unwrap_or(&Input::Null),
            new_entry.get("version").unwrap_or(&Input::Null),
        )?
        .ok_or("lock_integrity_changed_without_version")?;
        if !old_entry.equal_except(new_entry, &["version", "resolved", "integrity"])
            || [old_entry, new_entry]
                .iter()
                .any(|entry| entry.get("hasInstallScript").is_some_and(Input::truthy))
        {
            return Err("lock_package_metadata_or_install_script_changed");
        }
        validate_resolution(old_entry, name, leaf)?;
        validate_resolution(new_entry, name, leaf)?;
        let mut update = update;
        update["path"] = json!(path);
        updates.push(update);
    }
    Ok(updates)
}

/// Dispatch one JSON request without losing member order or integer precision.
pub fn handle(input: &str) -> Result<String, OpsError> {
    let request = Input::parse(input)
        .map_err(|err| OpsError::invalid_request(format!("request is not JSON: {err}")))?;
    let required = |key| {
        request
            .as_object()
            .and_then(|object| object.get(key))
            .ok_or_else(|| OpsError::invalid_request(format!("missing {key}")))
    };
    match required("op")?.as_str() {
        Some("version") => {
            let (prefix, parts) =
                version_text(required("value")?.as_str()).map_err(OpsError::failed)?;
            // The prefix is one of "", "^", "~"; parts are normalized ASCII
            // decimals. Emit them as integer tokens, never via u64 or f64.
            Ok(format!("[\"{prefix}\",[{}]]", parts.join(",")))
        }
        Some(op @ ("manifest_updates" | "lock_updates")) => {
            let (before, after) = (required("before")?, required("after")?);
            let result = if op == "manifest_updates" {
                manifest_updates(before, after)
            } else {
                lock_updates(before, after)
            };
            result
                .map(|updates| Value::Array(updates).to_string())
                .map_err(OpsError::failed)
        }
        _ => Err(OpsError::invalid_request("unknown op")),
    }
}
