//! Vault evidence query routing core (unstable).
//!
//! This crate ports the pure part of `vault_evidence_router.py`: the marker
//! constants, `classify_query`, `build_compile_command` and the decision flow
//! of `route_query`. Python remains authoritative until a separate owner
//! decision switches a controller.
//!
//! The crate is pure. It reads no environment variable, writes no query file,
//! spawns no process and reaches no network, and it never keeps query text.
//! `default_vault_root`, `resolve_agentmesh`, the temp query file and the
//! `agentmesh evidence compile` subprocess stay in the vault wrapper, which
//! hands this crate the already-resolved facts (`contract_exists`,
//! `agentmesh_available`, the runner outcome).

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

pub const CONTRACT_PATH: &str =
    "4_Project/Multica-Agent-Strategy/Research/okf-evidence-compiler-contract-v2.md";
pub const GRAPH_PATH: &str =
    "4_Project/Multica-Agent-Strategy/Data/okf-evidence-derived-graph-v2.json";
pub const DEFAULT_NAMESPACE: &str = "lane:multica-agent-strategy";

/// `DECISION_MARKERS`, in module order.
pub const DECISION_MARKERS: [&str; 13] = [
    "なぜ",
    "理由",
    "根拠",
    "判断",
    "決定",
    "方針",
    "制約",
    "adr",
    "tradeoff",
    "trade-off",
    "rationale",
    "decision",
    "why",
];

/// `AGENT_RUN_MARKERS`, in module order.
pub const AGENT_RUN_MARKERS: [&str; 10] = [
    "agentrun",
    "agent run",
    "run結果",
    "実行結果",
    "実行履歴",
    "完了根拠",
    "失敗理由",
    "rerun",
    "handoff",
    "status transition",
];

/// `REVIEWED_SCOPE_MARKERS`, in module order.
pub const REVIEWED_SCOPE_MARKERS: [&str; 10] = [
    "multica",
    "agentmesh",
    "okf",
    "evidence compiler",
    "autopilot",
    "pi oss",
    "backlog promoter",
    "todo runner",
    "coderabbit monitor",
    "vault split",
];

/// `RouteDecision(route, kind, reason)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub route: String,
    pub kind: Option<String>,
    pub reason: String,
}

impl RouteDecision {
    fn new(route: &str, kind: Option<&str>, reason: &str) -> Self {
        Self {
            route: route.to_owned(),
            kind: kind.map(str::to_owned),
            reason: reason.to_owned(),
        }
    }

    /// The Python `decision.__dict__` document.
    pub fn to_json(&self) -> Value {
        json!({ "route": self.route, "kind": self.kind, "reason": self.reason })
    }
}

/// Python `str.casefold` for the characters that matter to the markers.
///
/// Lowercasing is per character (Python's casefold has no final-sigma
/// context). The full-fold expansions that can produce marker letters are
/// listed explicitly: `ß`/`ẞ` -> `ss`, `ſ` -> `s`, the `ﬀ`..`ﬆ` ligatures and
/// `µ` -> `μ`. The Kelvin sign lowercases to `k` on its own.
fn casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ſ' => out.push('s'),
            'ς' => out.push('σ'),
            'µ' => out.push('μ'),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            other => out.extend(other.to_lowercase()),
        }
    }
    out
}

/// Python `str.isspace` (Unicode whitespace plus the `\x1c`-`\x1f` separators).
fn is_python_space(ch: char) -> bool {
    ch.is_whitespace() || ('\x1c'..='\x1f').contains(&ch)
}

/// `" ".join(query.casefold().split())`.
fn normalize(query: &str) -> String {
    let folded = casefold(query);
    folded
        .split(is_python_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_any(normalized: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| normalized.contains(marker))
}

/// `classify_query`.
pub fn classify_query(query: &str) -> RouteDecision {
    let normalized = normalize(query);
    if contains_any(&normalized, &AGENT_RUN_MARKERS) {
        return RouteDecision::new(
            "agentmesh_evidence",
            Some("AgentRun"),
            "agent_run_evidence_intent",
        );
    }
    if contains_any(&normalized, &DECISION_MARKERS) {
        if contains_any(&normalized, &REVIEWED_SCOPE_MARKERS) {
            return RouteDecision::new(
                "agentmesh_evidence",
                Some("Decision"),
                "decision_evidence_intent",
            );
        }
        return RouteDecision::new("qmd", None, "ambiguous_or_unreviewed_namespace");
    }
    RouteDecision::new("qmd", None, "general_vault_search")
}

/// Path components under Python `PurePath` rules: empty and `.` parts vanish,
/// `..` is kept, and both separators split.
fn components(path: &str) -> (bool, Vec<&str>) {
    let absolute = path.starts_with(['/', '\\']);
    let parts = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    (absolute, parts)
}

/// `query_path.relative_to(root).as_posix()`; `None` is Python's `ValueError`.
fn relative_posix(root: &str, query_path: &str) -> Option<String> {
    let (root_abs, root_parts) = components(root);
    let (query_abs, query_parts) = components(query_path);
    if root_abs != query_abs || !query_parts.starts_with(&root_parts) {
        return None;
    }
    let rest = &query_parts[root_parts.len()..];
    Some(if rest.is_empty() {
        ".".to_owned()
    } else {
        rest.join("/")
    })
}

/// `build_compile_command`; `None` when `query_path` is not under `root`.
pub fn build_compile_command(
    executable: &str,
    root: &str,
    query_path: &str,
    kind: &str,
    namespace: &str,
) -> Option<Vec<String>> {
    let relative = relative_posix(root, query_path)?;
    Some(
        [
            executable,
            "evidence",
            "compile",
            "--root",
            root,
            "--contract",
            CONTRACT_PATH,
            "--query-file",
            &relative,
            "--kind",
            kind,
            "--namespace",
            namespace,
            "--mode",
            "hybrid",
            "--graph",
            GRAPH_PATH,
        ]
        .iter()
        .map(|part| (*part).to_owned())
        .collect(),
    )
}

/// What the wrapper's runner produced for the compile command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerOutcome {
    Completed { returncode: i64, stdout: String },
    Timeout,
    StartFailed,
}

/// Already-resolved inputs of `route_query`.
#[derive(Debug, Clone)]
pub struct RouteInput<'a> {
    pub query: &'a str,
    pub force_kind: Option<&'a str>,
    pub contract_exists: Option<bool>,
    pub agentmesh_available: Option<bool>,
    pub runner: Option<RunnerOutcome>,
}

fn qmd_fallback(reason: &str) -> Value {
    json!({ "route": "qmd", "reason": reason, "fallback_required": true })
}

/// The `route_query` decision flow with injected I/O.
pub fn route_query(input: &RouteInput<'_>) -> Result<Value, OpsError> {
    let mut decision = classify_query(input.query);
    if let Some(kind) = input.force_kind.filter(|kind| !kind.is_empty()) {
        decision = RouteDecision::new("agentmesh_evidence", Some(kind), "caller_forced_evidence");
    }
    if decision.route != "agentmesh_evidence" {
        return Ok(json!({
            "route": "qmd",
            "reason": decision.reason,
            "fallback_required": false,
        }));
    }

    let required = |value: Option<bool>, name: &str| {
        value.ok_or_else(|| {
            OpsError::invalid_request(format!("{name} is required for an AgentMesh route"))
        })
    };
    if !required(input.contract_exists, "contract_exists")? {
        return Ok(qmd_fallback("contract_not_found"));
    }
    if !required(input.agentmesh_available, "agentmesh_available")? {
        return Ok(qmd_fallback("agentmesh_unavailable"));
    }

    let runner = input.runner.as_ref().ok_or_else(|| {
        OpsError::invalid_request("runner is required once the compile command can run")
    })?;
    let (returncode, stdout) = match runner {
        RunnerOutcome::Timeout => return Ok(qmd_fallback("agentmesh_timeout")),
        RunnerOutcome::StartFailed => return Ok(qmd_fallback("agentmesh_start_failed")),
        RunnerOutcome::Completed { returncode, stdout } => (*returncode, stdout),
    };
    if returncode != 0 {
        let mut result = qmd_fallback("agentmesh_compile_failed");
        result["exit_code"] = json!(returncode);
        return Ok(result);
    }
    let Ok(packet) = serde_json::from_str::<Value>(stdout) else {
        return Ok(qmd_fallback("agentmesh_invalid_json"));
    };
    let Value::Object(packet) = packet else {
        return Ok(qmd_fallback("agentmesh_invalid_packet"));
    };
    let has_evidence = packet
        .get("evidence")
        .and_then(Value::as_array)
        .is_some_and(|evidence| !evidence.is_empty());
    let graph_used = packet.get("mode_used").and_then(Value::as_str) == Some("hybrid");
    Ok(json!({
        "route": "agentmesh_evidence",
        "reason": decision.reason,
        "kind": decision.kind,
        "graph_used": graph_used,
        "fallback_required": !has_evidence,
        "packet": Value::Object(packet),
    }))
}

fn string_field<'a>(object: &'a Map<String, Value>, name: &str) -> Result<&'a str, OpsError> {
    object
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be a string")))
}

fn optional_bool(object: &Map<String, Value>, name: &str) -> Result<Option<bool>, OpsError> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{name} must be a boolean"
        ))),
    }
}

fn parse_runner(object: &Map<String, Value>) -> Result<Option<RunnerOutcome>, OpsError> {
    let runner = match object.get("runner") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(runner)) => runner,
        Some(_) => return Err(OpsError::invalid_request("runner must be an object")),
    };
    match string_field(runner, "outcome")? {
        "completed" => {
            let returncode = runner
                .get("returncode")
                .and_then(Value::as_i64)
                .ok_or_else(|| OpsError::invalid_request("runner.returncode must be an integer"))?;
            let stdout = match runner.get("stdout") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => text.clone(),
                Some(_) => return Err(OpsError::invalid_request("runner.stdout must be a string")),
            };
            Ok(Some(RunnerOutcome::Completed { returncode, stdout }))
        }
        "timeout" => Ok(Some(RunnerOutcome::Timeout)),
        "start_failed" => Ok(Some(RunnerOutcome::StartFailed)),
        _ => Err(OpsError::invalid_request("unknown runner outcome")),
    }
}

/// Handle one stdio request.
///
/// Operations: `classify` (`query`), `build_compile_command` (`executable`,
/// `root`, `query_path`, `kind`, optional `namespace`) and `evaluate_route`
/// (`query`, optional `force_kind`, `contract_exists`, `agentmesh_available`,
/// `runner`).
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be an object"));
    };
    let op = string_field(&request, "op")?;
    match op {
        "classify" => Ok(classify_query(string_field(&request, "query")?).to_json()),
        "build_compile_command" => {
            let namespace = match request.get("namespace") {
                None | Some(Value::Null) => DEFAULT_NAMESPACE,
                Some(_) => string_field(&request, "namespace")?,
            };
            let root = string_field(&request, "root")?;
            let query_path = string_field(&request, "query_path")?;
            build_compile_command(
                string_field(&request, "executable")?,
                root,
                query_path,
                string_field(&request, "kind")?,
                namespace,
            )
            .map(|command| json!(command))
            .ok_or_else(|| OpsError::invalid_request("query_path is not under root"))
        }
        "evaluate_route" => {
            let force_kind = match request.get("force_kind") {
                None | Some(Value::Null) => None,
                Some(_) => Some(string_field(&request, "force_kind")?),
            };
            route_query(&RouteInput {
                query: string_field(&request, "query")?,
                force_kind,
                contract_exists: optional_bool(&request, "contract_exists")?,
                agentmesh_available: optional_bool(&request, "agentmesh_available")?,
                runner: parse_runner(&request)?,
            })
        }
        _ => Err(OpsError::invalid_request("unknown op")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casefold_expands_marker_letters() {
        assert_eq!(
            normalize("  ſtatus\u{212A} \t\nSTRAßE "),
            "status\u{6B} strasse"
        );
        assert_eq!(normalize("ﬁ"), "fi");
    }

    #[test]
    fn relative_path_uses_posix_separators() {
        assert_eq!(
            relative_posix("/r", "/r/a/./b//c").as_deref(),
            Some("a/b/c")
        );
        assert_eq!(relative_posix("/r", "/r").as_deref(), Some("."));
        assert_eq!(relative_posix("/r", "/x/a"), None);
        assert_eq!(relative_posix("/r", "r/a"), None);
    }
}
