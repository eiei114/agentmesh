//! Coverage check for the embedded docs catalog.
//!
//! Shared between `build.rs` and `tests/docs_catalog_coverage.rs` (via `#[path]`) so the
//! guard that fails the build is the same code the tests exercise.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// File name prefixes the catalog refuses to reference; coverage ignores them too.
pub const NON_CATALOG_PREFIXES: [&str; 3] = ["pr-draft-", "release-draft-", "repair-"];

/// Ensure every `docs/*.md` (depth 1) is a catalog source or an explicit exclusion.
///
/// `catalog_sources` are `docs/<file>.md` paths; `excluded` are `(source, reason)` pairs.
pub fn check_docs_coverage(
    docs_dir: &Path,
    catalog_sources: &[&str],
    excluded: &[(&str, &str)],
) -> Result<(), String> {
    let mut errors = Vec::new();
    let catalogued: BTreeSet<&str> = catalog_sources.iter().copied().collect();

    let mut excluded_sources = BTreeSet::new();
    for (source, reason) in excluded {
        if reason.trim().is_empty() {
            errors.push(format!("excluded document {source:?} has empty reason"));
        }
        if !excluded_sources.insert(*source) {
            errors.push(format!("duplicate excluded document: {source}"));
        }
        if catalogued.contains(source) {
            errors.push(format!(
                "document {source:?} is both catalogued and excluded"
            ));
        }
        if !docs_dir.parent().unwrap_or(docs_dir).join(source).is_file() {
            errors.push(format!("excluded document {source:?} does not exist"));
        }
    }

    let entries = fs::read_dir(docs_dir)
        .map_err(|err| format!("read docs directory {}: {err}", docs_dir.display()))?;
    let mut missing = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("read docs directory entry: {err}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|v| v.to_str()) else {
            continue;
        };
        if !file_name.ends_with(".md")
            || file_name == "AGENTS.md"
            || NON_CATALOG_PREFIXES
                .iter()
                .any(|prefix| file_name.starts_with(prefix))
        {
            continue;
        }
        let source = format!("docs/{file_name}");
        if !catalogued.contains(source.as_str()) && !excluded_sources.contains(source.as_str()) {
            missing.push(source);
        }
    }
    missing.sort();
    for source in missing {
        errors.push(format!(
            "docs file {source} is neither a catalog source nor listed in [[excluded]] in docs/agentmesh-docs.toml"
        ));
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}
