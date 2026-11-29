//! Offline classification of already-loaded npm manifests and v3 lockfiles.

mod decimal;
mod wire;

use std::cmp::Ordering;

use agentmesh_ops_kit::{parse_request, OpsError};
use serde_json::{json, Map, Number, Value};
use wire::Fields;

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
    const INVALID: &str = "unsupported_version_range";
    let text = value.as_str().ok_or(INVALID)?;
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

// Python compares JSON numbers by value, including bools (a subclass of int).
fn numeric(value: &Value) -> Option<Number> {
    match value {
        Value::Number(n) => Some(n.clone()),
        Value::Bool(b) => Some(Number::from(u8::from(*b))),
        _ => None,
    }
}

fn numeric_equal(a: &Number, b: &Number) -> bool {
    fn integer(n: &Number) -> Option<i128> {
        n.as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
    }
    match (integer(a), integer(b)) {
        (Some(a), Some(b)) => a == b,
        (None, None) => a == b,
        (Some(i), None) | (None, Some(i)) => {
            let f = if a.is_f64() { a } else { b }.as_f64().expect("JSON float");
            f.fract() == 0.0
                && (if f == 0.0 {
                    i == 0
                } else {
                    format!("{f:.0}") == i.to_string()
                })
        }
    }
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => equal_except(a, b, &[]),
        _ => match (numeric(a), numeric(b)) {
            (Some(a), Some(b)) => numeric_equal(&a, &b),
            _ => a == b,
        },
    }
}

fn equal_except(a: &Map<String, Value>, b: &Map<String, Value>, ignored: &[&str]) -> bool {
    a.iter()
        .filter(|(k, _)| !ignored.contains(&k.as_str()))
        .all(|(k, v)| b.get(k).is_some_and(|other| equal(v, other)))
        && b.keys()
            .all(|k| ignored.contains(&k.as_str()) || a.contains_key(k))
}

fn dependency_update(
    group: &str,
    name: &str,
    old: &Value,
    new: &Value,
) -> Result<Option<Value>, &'static str> {
    if equal(old, new) {
        return Ok(None);
    }
    if SDK_NAMES.contains(&name) {
        return Err("pi_sdk_owned_by_template_wave");
    }
    let (prefix, a) = version(old)?;
    let (new_prefix, b) = version(new)?;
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

fn manifest_updates(
    before: &Value,
    after: &Value,
    raw_before: &str,
) -> Result<Vec<Value>, &'static str> {
    let (Some(before), Some(after)) = (before.as_object(), after.as_object()) else {
        return Err("manifest_schema_invalid");
    };
    if !equal_except(before, after, &GROUPS) {
        return Err("non_dependency_manifest_change");
    }
    let mut updates = Vec::new();
    let empty = Value::Object(Map::new());
    let fields = Fields::read(raw_before);
    for group in GROUPS {
        let old = before.get(group).unwrap_or(&empty);
        let new = after.get(group).unwrap_or(&empty);
        let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else {
            return Err("dependency_added_or_removed");
        };
        if old.len() != new.len() || old.keys().any(|key| !new.contains_key(key)) {
            return Err("dependency_added_or_removed");
        }
        for (name, _) in Fields::read(fields.get(group)).iter() {
            if let Some(update) = dependency_update(group, name, &old[name], &new[name])? {
                updates.push(update);
            }
        }
    }
    Ok(updates)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn valid_name_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

fn validate_resolution(
    entry: &Map<String, Value>,
    name: &str,
    leaf: &str,
) -> Result<(), &'static str> {
    let version = entry["version"]
        .as_str()
        .ok_or("unsupported_version_range")?;
    let expected = format!("https://registry.npmjs.org/{name}/-/{leaf}-{version}.tgz");
    if entry.get("resolved").and_then(Value::as_str) != Some(expected.as_str()) {
        return Err("lock_tarball_not_canonical_npm_registry");
    }
    let Some(encoded) = entry
        .get("integrity")
        .and_then(Value::as_str)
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

fn lock_updates(
    before: &Value,
    after: &Value,
    raw_before: &str,
) -> Result<Vec<Value>, &'static str> {
    const SCHEMA: &str = "unsupported_npm_lock_schema";
    let before = before.as_object().ok_or(SCHEMA)?;
    let after = after.as_object().ok_or(SCHEMA)?;
    let package_map = |root: &Map<String, Value>| {
        root.get("lockfileVersion")
            .is_some_and(|v| equal(v, &json!(3)))
    };
    if !package_map(before) || !package_map(after) {
        return Err(SCHEMA);
    }
    let old = before
        .get("packages")
        .and_then(Value::as_object)
        .ok_or(SCHEMA)?;
    let new = after
        .get("packages")
        .and_then(Value::as_object)
        .ok_or(SCHEMA)?;
    if !equal_except(before, after, &["packages"]) {
        return Err("lock_root_metadata_changed");
    }
    if old.len() != new.len() || old.keys().any(|key| !new.contains_key(key)) {
        return Err("lock_dependency_graph_changed");
    }
    let mut updates = Vec::new();
    let packages = Fields::read(Fields::read(raw_before).get("packages"));
    for (path, raw_entry) in packages.iter() {
        let a = &old[path];
        let b = &new[path];
        if equal(a, b) {
            continue;
        }
        let (Some(old_entry), Some(new_entry)) = (a.as_object(), b.as_object()) else {
            return Err("lock_workspace_metadata_changed");
        };
        let Some((_, name)) = path.rsplit_once("node_modules/") else {
            for mut update in manifest_updates(a, b, raw_entry)? {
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
        let update = dependency_update("resolved_lock", name, &a["version"], &b["version"])?
            .ok_or("lock_integrity_changed_without_version")?;
        if !equal_except(old_entry, new_entry, &["version", "resolved", "integrity"])
            || [a, b]
                .iter()
                .any(|entry| truthy(&entry["hasInstallScript"]))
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

/// Dispatch one JSON request and return a JSON document on success. Take the
/// original text so the first rejection and update order match Python dicts.
pub fn handle(input: &str) -> Result<String, OpsError> {
    let request = parse_request(input)?;
    let required = |key| {
        request
            .get(key)
            .ok_or_else(|| OpsError::invalid_request(format!("missing {key}")))
    };
    match required("op")?.as_str() {
        Some("version") => {
            let (prefix, parts) = version(required("value")?).map_err(OpsError::failed)?;
            // The prefix is one of "", "^", "~"; parts are normalized ASCII
            // decimals. Emit them as integer tokens, never via u64 or f64.
            Ok(format!("[\"{prefix}\",[{}]]", parts.join(",")))
        }
        Some(op @ ("manifest_updates" | "lock_updates")) => {
            let (before, after) = (required("before")?, required("after")?);
            let raw_before = Fields::read(input).get("before");
            let result = if op == "manifest_updates" {
                manifest_updates(before, after, raw_before)
            } else {
                lock_updates(before, after, raw_before)
            };
            result
                .map(|updates| Value::Array(updates).to_string())
                .map_err(OpsError::failed)
        }
        _ => Err(OpsError::invalid_request("unknown op")),
    }
}
