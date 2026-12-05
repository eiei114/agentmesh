//! Managed-project resolution over the registry crate's project shape.
//!
//! This ports `projects_by_multica_id` and `resolve_managed_project` from
//! `managed_projects_registry.py`. The record below repeats the field names of
//! `agentmesh_ops_managed_projects_registry::ManagedProject`, so a registry
//! response is a valid request without a conversion step; the two crates stay
//! independent — no path dependency in either direction — so this slice can be
//! ported and reviewed on its own.
//!
//! Resolving a project is a read-only decision: nothing here loads the
//! registry, writes a ledger or touches a vault.

use std::collections::BTreeMap;

use agentmesh_ops_kit::OpsError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// A managed project, in the shape the registry crate emits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedProject {
    /// Project's stable registry key.
    pub key: String,
    /// Multica project UUID, or an empty string for a missing ID.
    pub multica_project_id: String,
    /// Human-readable project name.
    pub project_name: String,
    /// Repository or workspace label.
    pub workspace_path: String,
    /// Project status from its source table.
    pub status: String,
    /// Project priority from its source table.
    pub priority: String,
    /// Project lead from its source table.
    pub lead: String,
    /// Notes or the portfolio role, depending on the source table.
    pub notes: String,
    /// Obsidian project path from the import-mapping table.
    pub obsidian_project_path: String,
    /// Local issue directory from the import-mapping table.
    pub local_issue_dir: String,
    /// Local issue filename glob from the import-mapping table.
    pub local_issue_glob: String,
    /// Whether local issue import is enabled.
    pub import_enabled: bool,
}

/// Index the projects by their Multica project ID, dropping the ones without one.
///
/// Python's dict comprehension keeps the last project it sees for a repeated
/// ID; a JSON object has no iteration order, so this walks the project map in
/// key order and the greatest key wins. A duplicate ID is a registry error the
/// loader does not check, so no real registry reaches that branch.
pub fn projects_by_multica_id(
    projects: &BTreeMap<String, ManagedProject>,
) -> BTreeMap<String, ManagedProject> {
    let mut index = BTreeMap::new();
    for project in projects.values() {
        if !project.multica_project_id.is_empty() {
            index.insert(project.multica_project_id.clone(), project.clone());
        }
    }
    index
}

/// Resolve an issue's managed project by its `project_key`, then by its project ID.
///
/// `project_key` is trimmed first, so a whitespace-only key skips the key
/// branch and never matches. A caller-supplied `projects_by_id` wins over the
/// computed index and is never filled in from the projects map, so an index
/// missing a key resolves to `None` instead of falling back.
///
/// # Errors
///
/// A non-scalar `issue["project_id"]` — an object or a non-empty array — is
/// rejected rather than rendered the way Python's `str()` would.
pub fn resolve_managed_project(
    issue: &Map<String, Value>,
    projects: &BTreeMap<String, ManagedProject>,
    project_key: &str,
    projects_by_id: Option<&BTreeMap<String, ManagedProject>>,
) -> Result<Option<ManagedProject>, OpsError> {
    let key = project_key.trim();
    if !key.is_empty() {
        if let Some(project) = projects.get(key) {
            return Ok(Some(project.clone()));
        }
    }
    let computed;
    let lookup = match projects_by_id {
        Some(supplied) => supplied,
        None => {
            computed = projects_by_multica_id(projects);
            &computed
        }
    };
    Ok(lookup.get(&issue_project_id(issue)?).cloned())
}

/// Python's `str(issue.get("project_id") or "")`.
fn issue_project_id(issue: &Map<String, Value>) -> Result<String, OpsError> {
    match issue.get("project_id") {
        None => Ok(String::new()),
        Some(value) => python_str_or_empty(value),
    }
}

fn python_str_or_empty(value: &Value) -> Result<String, OpsError> {
    match value {
        Value::Null | Value::Bool(false) => Ok(String::new()),
        Value::Bool(true) => Ok("True".to_owned()),
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number_or_empty(number)),
        Value::Array(items) if items.is_empty() => Ok(String::new()),
        Value::Object(map) if map.is_empty() => Ok(String::new()),
        Value::Array(_) | Value::Object(_) => Err(OpsError::invalid_request(
            "issue.project_id must be a JSON scalar, not a non-empty array or object",
        )),
    }
}

fn number_or_empty(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        return if value == 0 {
            String::new()
        } else {
            value.to_string()
        };
    }
    if let Some(value) = number.as_u64() {
        return if value == 0 {
            String::new()
        } else {
            value.to_string()
        };
    }
    let value = number.as_f64().unwrap_or(0.0);
    if value == 0.0 {
        String::new()
    } else {
        format!("{value:?}")
    }
}

/// Handle one request: `op` names the Python function, the rest are its arguments.
pub fn handle_request(request: Value) -> Result<Value, OpsError> {
    let Some(object) = request.as_object() else {
        return Err(OpsError::invalid_request("request must be a JSON object"));
    };
    let Some(op) = object.get("op").and_then(Value::as_str) else {
        return Err(OpsError::invalid_request("op must be a string"));
    };
    match op {
        "projects_by_multica_id" => {
            let projects = projects_argument(object, "projects")?;
            to_value(projects_by_multica_id(&projects))
        }
        "resolve_managed_project" => {
            let projects = projects_argument(object, "projects")?;
            let Some(issue) = object.get("issue").and_then(Value::as_object) else {
                return Err(OpsError::invalid_request(
                    "issue must be a JSON object of issue fields",
                ));
            };
            let project_key = project_key_argument(object)?;
            let projects_by_id = match object.get("projects_by_id") {
                None | Some(Value::Null) => None,
                Some(_) => Some(projects_argument(object, "projects_by_id")?),
            };
            let resolved =
                resolve_managed_project(issue, &projects, &project_key, projects_by_id.as_ref())?;
            to_value(resolved)
        }
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn projects_argument(
    object: &Map<String, Value>,
    field: &str,
) -> Result<BTreeMap<String, ManagedProject>, OpsError> {
    let Some(value) = object.get(field) else {
        return Err(OpsError::invalid_request(format!(
            "{field} must be an object of managed projects keyed by project_key"
        )));
    };
    serde_json::from_value(value.clone()).map_err(|error| {
        OpsError::invalid_request(format!(
            "{field} must be an object of managed projects keyed by project_key: {error}"
        ))
    })
}

fn project_key_argument(object: &Map<String, Value>) -> Result<String, OpsError> {
    match object.get("project_key") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(OpsError::invalid_request("project_key must be a string")),
    }
}

fn to_value<T: Serialize>(value: T) -> Result<Value, OpsError> {
    serde_json::to_value(value)
        .map_err(|error| OpsError::failed(format!("cannot serialize the result: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project(key: &str, multica_project_id: &str) -> ManagedProject {
        ManagedProject {
            key: key.to_owned(),
            multica_project_id: multica_project_id.to_owned(),
            project_name: format!("{key} name"),
            workspace_path: format!("{key} workspace"),
            status: "active".to_owned(),
            priority: "high".to_owned(),
            lead: "lead".to_owned(),
            notes: String::new(),
            obsidian_project_path: format!("projects/{key}"),
            local_issue_dir: format!("issues/{key}"),
            local_issue_glob: "*.md".to_owned(),
            import_enabled: true,
        }
    }

    fn projects(entries: &[(&str, &str)]) -> BTreeMap<String, ManagedProject> {
        entries
            .iter()
            .map(|(key, id)| ((*key).to_owned(), project(key, id)))
            .collect()
    }

    #[test]
    fn drops_projects_without_a_multica_id() {
        let index = projects_by_multica_id(&projects(&[("a", "id-a"), ("b", ""), ("c", "id-c")]));
        assert_eq!(index.keys().collect::<Vec<_>>(), ["id-a", "id-c"]);
        assert_eq!(index["id-c"].key, "c");
    }

    #[test]
    fn trims_the_key_but_never_the_lookup_id() {
        let map = projects(&[("core", "id-core")]);
        let issue = json!({"project_id": "id-core"});
        assert_eq!(
            resolve_managed_project(issue.as_object().unwrap(), &map, "  core  ", None)
                .unwrap()
                .map(|project| project.key),
            Some("core".to_owned())
        );
        assert_eq!(
            resolve_managed_project(issue.as_object().unwrap(), &map, "   ", None)
                .unwrap()
                .map(|project| project.key),
            Some("core".to_owned())
        );
        // A padded issue id is a different key, exactly as Python's `str` is.
        let padded = json!({"project_id": " id-core "});
        assert!(
            resolve_managed_project(padded.as_object().unwrap(), &map, "", None)
                .unwrap()
                .is_none()
        );
    }
}
