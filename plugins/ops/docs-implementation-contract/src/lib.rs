//! Docs/implementation contract drift lint (unstable).
//!
//! This crate ports `docs_implementation_contract_lint.py`, the G11 guardrail
//! lint that compares a documented public contract with the implementation's
//! exported contract. Python remains authoritative until a separate owner
//! decision switches a controller.
//!
//! The crate is pure. It reads no file, runs no Multica or Git command, reaches
//! no network and owns no state file: a request carries the contract objects,
//! or the document text the vault wrapper already read, plus a caller-supplied
//! label that replaces the path in the "must be JSON or contain exactly one
//! fenced block" message.
//!
//! Operations (every request has an `op` string):
//!
//! | `op` | Request fields | Result |
//! | --- | --- | --- |
//! | `normalize_contract` | `contract` | the normalized contract |
//! | `load_contract` | `text`, optional `label` | the normalized contract |
//! | `lint_docs_implementation_contract` | `documented`, `implemented` | the violation list |
//! | `assert_docs_implementation_contract` | `documented`, `implemented` | `{drift, message}` |
//! | `main` | `documented` or `documented_text` (+ `documented_label`), same for `implemented` | the CLI payload |
//!
//! A contract that cannot be parsed deterministically is not an `error`
//! document: every operation returns
//! `{"ok": false, "error_code": "contract_format", "error": "<message>"}` and
//! [`respond_with_status`] maps it to exit code 2, as the Python CLI does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use agentmesh_ops_kit::OpsError;
use regex::Regex;
use serde_json::{json, Map, Number, Value};

/// `CONTRACT_SCHEMA_VERSION`.
pub const CONTRACT_SCHEMA_VERSION: &str = "docs-implementation-contract.v1";

/// `TOP_LEVEL_KEYS`.
const TOP_LEVEL_KEYS: [&str; 8] = [
    "schema_version",
    "name",
    "commands",
    "fields",
    "preconditions",
    "targets",
    "routes",
    "counts",
];

/// `COMMAND_KEYS`.
const COMMAND_KEYS: [&str; 2] = ["options", "preconditions"];

/// `SET_FIELDS`, in module order.
const SET_FIELDS: [&str; 4] = ["fields", "preconditions", "targets", "routes"];

/// Exit code of the `main` operation when violations exist.
pub const EXIT_VIOLATIONS: u8 = 1;
/// Exit code of a contract format failure.
pub const EXIT_CONTRACT_FORMAT: u8 = 2;

/// `CONTRACT_FENCE_RE`. `\s` also covers `\x1c`-`\x1f`, which Python counts as
/// whitespace and Rust's Unicode `\s` does not.
static CONTRACT_FENCE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)```docs-implementation-contract-json[\s\x1c-\x1f]*\n(.*?)\n```")
        .expect("contract fence pattern is valid")
});

/// Why a contract operation did not produce its normal result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    /// `ContractFormatError` (or a JSON decode error): payload plus exit 2.
    Format(String),
    /// A condition Python does not handle (an uncaught `TypeError`).
    Failed(String),
}

fn format_error<T>(message: impl Into<String>) -> Result<T, ContractError> {
    Err(ContractError::Format(message.into()))
}

/// Python `str.isspace()` for one code point.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// Python truthiness of a JSON value.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|f| f != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Whether Python's `str.isprintable()` would keep this code point in a
/// `repr`. Unassigned and private-use code points are treated as printable.
fn is_py_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() || is_py_space(c) {
        return false;
    }
    !matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
    )
}

/// Python `repr(str)`.
fn py_str_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            c if c == quote || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if is_py_printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// Python `repr(float)`.
fn py_float_repr(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("scientific notation has an exponent");
    let exponent: i32 = exponent.parse().expect("exponent is an integer");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if !(-4..16).contains(&exponent) {
        let head = &digits[..1];
        let tail = &digits[1..];
        let mantissa = if tail.is_empty() {
            head.to_owned()
        } else {
            format!("{head}.{tail}")
        };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{mantissa}e{exponent_sign}{:02}", exponent.abs());
    }
    if exponent >= 0 {
        let whole = usize::try_from(exponent).expect("exponent is non-negative") + 1;
        if digits.len() <= whole {
            format!("{sign}{digits}{}.0", "0".repeat(whole - digits.len()))
        } else {
            format!("{sign}{}.{}", &digits[..whole], &digits[whole..])
        }
    } else {
        let zeros = usize::try_from(-exponent - 1).expect("exponent is negative");
        format!("{sign}0.{}{digits}", "0".repeat(zeros))
    }
}

/// Python `repr` of a JSON value.
fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number_repr(number),
        Value::String(text) => py_str_repr(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{}: {}", py_str_repr(key), py_repr(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn number_repr(number: &Number) -> String {
    if number.is_i64() || number.is_u64() {
        number.to_string()
    } else {
        py_float_repr(number.as_f64().unwrap_or(f64::NAN))
    }
}

/// Python `str(value)`.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => py_repr(other),
    }
}

/// `sorted(items)!r` for a list of strings: `['a', 'b']`.
fn py_sorted_repr(items: &BTreeSet<&str>) -> String {
    let parts: Vec<String> = items.iter().map(|item| py_str_repr(item)).collect();
    format!("[{}]", parts.join(", "))
}

/// `_as_string_list`.
fn as_string_list(value: Option<&Value>, field_name: &str) -> Result<Vec<String>, ContractError> {
    let items: Vec<&Value> = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(text @ Value::String(_)) => vec![text],
        Some(Value::Array(items)) => items.iter().collect(),
        Some(_) => {
            return format_error(format!("{field_name} must be a string or list of strings"))
        }
    };
    let mut normalized = BTreeSet::new();
    for item in items {
        match item {
            Value::String(text) if !py_strip(text).is_empty() => {
                normalized.insert(py_strip(text).to_owned());
            }
            _ => {
                return format_error(format!(
                    "{field_name} contains a non-empty string requirement violation"
                ))
            }
        }
    }
    Ok(normalized.into_iter().collect())
}

/// `_normalize_counts`.
fn normalize_counts(value: Option<&Value>) -> Result<BTreeMap<String, Number>, ContractError> {
    let map = match value {
        None | Some(Value::Null) => return Ok(BTreeMap::new()),
        Some(Value::Object(map)) => map,
        Some(_) => return format_error("counts must be an object"),
    };
    let mut normalized = BTreeMap::new();
    for (key, count) in map {
        if py_strip(key).is_empty() {
            return format_error("counts keys must be non-empty strings");
        }
        match count {
            Value::Number(number) if number.is_i64() || number.is_u64() => {
                normalized.insert(py_strip(key).to_owned(), number.clone());
            }
            _ => return format_error(format!("counts.{key} must be an integer")),
        }
    }
    Ok(normalized)
}

/// One command's normalized spec.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CommandSpec {
    options: Vec<String>,
    preconditions: Vec<String>,
}

/// `_normalize_command_spec`.
fn normalize_command_spec(command: &str, spec: &Value) -> Result<CommandSpec, ContractError> {
    let empty = Map::new();
    let list_payload;
    let payload: &Map<String, Value> = match spec {
        Value::Null => &empty,
        Value::Array(_) => {
            let mut map = Map::new();
            map.insert("options".to_owned(), spec.clone());
            list_payload = map;
            &list_payload
        }
        Value::Object(map) => {
            let unknown: BTreeSet<&str> = map
                .keys()
                .map(String::as_str)
                .filter(|key| !COMMAND_KEYS.contains(key))
                .collect();
            if !unknown.is_empty() {
                return format_error(format!(
                    "commands.{command} has unsupported keys: {}",
                    py_sorted_repr(&unknown)
                ));
            }
            map
        }
        _ => {
            return format_error(format!(
                "commands.{command} must be an object, list of options, or null"
            ))
        }
    };
    Ok(CommandSpec {
        options: as_string_list(
            payload.get("options"),
            &format!("commands.{command}.options"),
        )?,
        preconditions: as_string_list(
            payload.get("preconditions"),
            &format!("commands.{command}.preconditions"),
        )?,
    })
}

/// A contract after `normalize_contract`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    name: String,
    commands: BTreeMap<String, CommandSpec>,
    counts: BTreeMap<String, Number>,
    sets: [Vec<String>; 4],
}

impl Contract {
    /// The normalized contract as Python's `normalize_contract` returns it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let commands: Map<String, Value> = self
            .commands
            .iter()
            .map(|(command, spec)| {
                (
                    command.clone(),
                    json!({ "options": spec.options, "preconditions": spec.preconditions }),
                )
            })
            .collect();
        let counts: Map<String, Value> = self
            .counts
            .iter()
            .map(|(key, count)| (key.clone(), Value::Number(count.clone())))
            .collect();
        let mut out = Map::new();
        out.insert("schema_version".to_owned(), json!(CONTRACT_SCHEMA_VERSION));
        out.insert("name".to_owned(), json!(self.name));
        out.insert("commands".to_owned(), Value::Object(commands));
        out.insert("counts".to_owned(), Value::Object(counts));
        for (field, items) in SET_FIELDS.iter().zip(&self.sets) {
            out.insert((*field).to_owned(), json!(items));
        }
        Value::Object(out)
    }
}

/// `normalize_contract`.
pub fn normalize_contract(data: &Value) -> Result<Contract, ContractError> {
    let Value::Object(data) = data else {
        return format_error("contract root must be a JSON object");
    };
    let unknown: BTreeSet<&str> = data
        .keys()
        .map(String::as_str)
        .filter(|key| !TOP_LEVEL_KEYS.contains(key))
        .collect();
    if !unknown.is_empty() {
        return format_error(format!(
            "contract has unsupported keys: {}",
            py_sorted_repr(&unknown)
        ));
    }
    match data.get("schema_version") {
        None | Some(Value::Null) => {}
        Some(Value::String(version)) if version == CONTRACT_SCHEMA_VERSION => {}
        Some(_) => {
            return format_error(format!(
                "schema_version must be {}",
                py_str_repr(CONTRACT_SCHEMA_VERSION)
            ))
        }
    }

    let empty_spec = Value::Object(Map::new());
    let mut raw_commands: Vec<(&str, &Value)> = Vec::new();
    match data.get("commands") {
        None => {}
        Some(value) if !py_truthy(value) => {}
        Some(Value::Array(items)) => {
            // `{command: {} for command in raw_commands}` hashes every element
            // first; Python raises an uncaught TypeError for a list or dict.
            if items
                .iter()
                .any(|item| matches!(item, Value::Array(_) | Value::Object(_)))
            {
                return Err(ContractError::Failed(
                    "commands list contains an unhashable entry".to_owned(),
                ));
            }
            for item in items {
                // Only strings can name a command; the other hashable JSON
                // scalars fail the same "non-empty strings" check as Python.
                let Value::String(command) = item else {
                    return format_error("commands keys must be non-empty strings");
                };
                raw_commands.push((command, &empty_spec));
            }
        }
        Some(Value::Object(map)) => {
            raw_commands.extend(map.iter().map(|(command, spec)| (command.as_str(), spec)));
        }
        Some(_) => return format_error("commands must be an object or list of command strings"),
    }

    let mut commands = BTreeMap::new();
    for (key, spec) in raw_commands {
        let command = py_strip(key);
        if command.is_empty() {
            return format_error("commands keys must be non-empty strings");
        }
        commands.insert(command.to_owned(), normalize_command_spec(command, spec)?);
    }

    let name_value = data.get("name");
    let name = match name_value {
        Some(value) if py_truthy(value) => py_strip(&py_str(value)).to_owned(),
        _ => String::new(),
    };
    let counts = normalize_counts(data.get("counts"))?;
    let mut sets: [Vec<String>; 4] = Default::default();
    for (slot, field) in sets.iter_mut().zip(SET_FIELDS) {
        *slot = as_string_list(data.get(field), field)?;
    }
    Ok(Contract {
        name,
        commands,
        counts,
        sets,
    })
}

/// `_load_json_or_markdown_contract`.
pub fn load_json_or_markdown_contract(text: &str, label: &str) -> Result<Value, ContractError> {
    let text = text.trim_start_matches('\u{feff}');
    let stripped = py_strip(text);
    let body = if stripped.starts_with('{') {
        stripped
    } else {
        let mut matches = CONTRACT_FENCE_RE.captures_iter(text);
        match (matches.next(), matches.next()) {
            (Some(only), None) => only.get(1).map_or("", |body| body.as_str()),
            _ => {
                return format_error(format!(
                    "{label} must be JSON or contain exactly one docs-implementation-contract-json fenced block"
                ))
            }
        }
    };
    serde_json::from_str(body).map_err(|err| ContractError::Format(err.to_string()))
}

/// `load_contract`: load then normalize, in that order.
pub fn load_contract(text: &str, label: &str) -> Result<Contract, ContractError> {
    normalize_contract(&load_json_or_markdown_contract(text, label)?)
}

/// `ContractViolation`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractViolation {
    pub code: String,
    pub subject: String,
    pub detail: String,
    pub documented: Value,
    pub implemented: Value,
}

impl ContractViolation {
    /// `_violation_dict`.
    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({
            "code": self.code,
            "subject": self.subject,
            "detail": self.detail,
            "documented": self.documented,
            "implemented": self.implemented,
        })
    }
}

/// `_set_violations`.
fn set_violations(
    kind: &str,
    documented: &BTreeSet<&str>,
    implemented: &BTreeSet<&str>,
    subject_prefix: &str,
) -> Vec<ContractViolation> {
    let mut violations = Vec::new();
    for item in documented.difference(implemented) {
        violations.push(ContractViolation {
            code: format!("documented_{kind}_not_implemented"),
            subject: format!("{subject_prefix}{item}"),
            detail: format!(
                "docs declare {kind} that implementation contract does not expose: {item}"
            ),
            documented: json!(item),
            implemented: Value::Null,
        });
    }
    for item in implemented.difference(documented) {
        violations.push(ContractViolation {
            code: format!("implemented_{kind}_not_documented"),
            subject: format!("{subject_prefix}{item}"),
            detail: format!("implementation exposes {kind} that docs contract omits: {item}"),
            documented: Value::Null,
            implemented: json!(item),
        });
    }
    violations
}

fn str_set(items: &[String]) -> BTreeSet<&str> {
    items.iter().map(String::as_str).collect()
}

/// `lint_docs_implementation_contract` over already normalized contracts.
#[must_use]
pub fn lint_contracts(documented: &Contract, implemented: &Contract) -> Vec<ContractViolation> {
    let mut violations = Vec::new();
    let documented_commands: BTreeSet<&str> =
        documented.commands.keys().map(String::as_str).collect();
    let implemented_commands: BTreeSet<&str> =
        implemented.commands.keys().map(String::as_str).collect();
    violations.extend(set_violations(
        "command",
        &documented_commands,
        &implemented_commands,
        "",
    ));

    for command in documented_commands.intersection(&implemented_commands) {
        let documented_spec = &documented.commands[*command];
        let implemented_spec = &implemented.commands[*command];
        violations.extend(set_violations(
            "option",
            &str_set(&documented_spec.options),
            &str_set(&implemented_spec.options),
            &format!("{command} "),
        ));
        violations.extend(set_violations(
            "precondition",
            &str_set(&documented_spec.preconditions),
            &str_set(&implemented_spec.preconditions),
            &format!("{command} requires "),
        ));
    }

    for (index, field) in SET_FIELDS.iter().enumerate() {
        let kind = &field[..field.len() - 1];
        violations.extend(set_violations(
            kind,
            &str_set(&documented.sets[index]),
            &str_set(&implemented.sets[index]),
            "",
        ));
    }

    let documented_counts = &documented.counts;
    let implemented_counts = &implemented.counts;
    for (key, count) in documented_counts {
        if !implemented_counts.contains_key(key) {
            violations.push(ContractViolation {
                code: "documented_count_not_implemented".to_owned(),
                subject: key.clone(),
                detail: format!(
                    "docs declare count that implementation contract does not expose: {key}"
                ),
                documented: Value::Number(count.clone()),
                implemented: Value::Null,
            });
        }
    }
    for (key, count) in implemented_counts {
        if !documented_counts.contains_key(key) {
            violations.push(ContractViolation {
                code: "implemented_count_not_documented".to_owned(),
                subject: key.clone(),
                detail: format!("implementation exposes count that docs contract omits: {key}"),
                documented: Value::Null,
                implemented: Value::Number(count.clone()),
            });
        }
    }
    for (key, documented_count) in documented_counts {
        if let Some(implemented_count) = implemented_counts.get(key) {
            if documented_count != implemented_count {
                violations.push(ContractViolation {
                    code: "count_mismatch".to_owned(),
                    subject: key.clone(),
                    detail: format!(
                        "docs declare count {documented_count} but implementation exposes {implemented_count}"
                    ),
                    documented: Value::Number(documented_count.clone()),
                    implemented: Value::Number(implemented_count.clone()),
                });
            }
        }
    }
    violations
}

/// `lint_docs_implementation_contract`: both inputs are normalized first.
pub fn lint_docs_implementation_contract(
    documented: &Value,
    implemented: &Value,
) -> Result<Vec<ContractViolation>, ContractError> {
    let documented = normalize_contract(documented)?;
    let implemented = normalize_contract(implemented)?;
    Ok(lint_contracts(&documented, &implemented))
}

/// `assert_docs_implementation_contract`: the drift message, if any.
#[must_use]
pub fn drift_message(violations: &[ContractViolation]) -> Option<String> {
    if violations.is_empty() {
        return None;
    }
    let summary: Vec<String> = violations
        .iter()
        .take(8)
        .map(|violation| format!("{}:{}", violation.code, violation.subject))
        .collect();
    Some(format!(
        "docs/implementation contract drift ({}): {}",
        violations.len(),
        summary.join("; ")
    ))
}

fn format_payload(message: &str) -> Value {
    json!({ "ok": false, "error_code": "contract_format", "error": message })
}

fn into_result(result: Result<Value, ContractError>) -> Result<Value, OpsError> {
    match result {
        Ok(value) => Ok(value),
        Err(ContractError::Format(message)) => Ok(format_payload(&message)),
        Err(ContractError::Failed(message)) => Err(OpsError::failed(message)),
    }
}

fn field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a Value, OpsError> {
    request
        .get(name)
        .ok_or_else(|| OpsError::invalid_request(format!("{name} is required")))
}

fn text_field<'a>(request: &'a Map<String, Value>, name: &str) -> Result<&'a str, OpsError> {
    field(request, name)?
        .as_str()
        .ok_or_else(|| OpsError::invalid_request(format!("{name} must be a string")))
}

fn label_field<'a>(
    request: &'a Map<String, Value>,
    name: &str,
    default: &'a str,
) -> Result<&'a str, OpsError> {
    match request.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(label)) => Ok(label),
        Some(_) => Err(OpsError::invalid_request(format!(
            "{name} must be a string"
        ))),
    }
}

/// Loads one side of the `main` operation: a contract object or document text.
fn load_side(
    request: &Map<String, Value>,
    side: &str,
) -> Result<Result<Contract, ContractError>, OpsError> {
    let text_key = format!("{side}_text");
    match (request.get(side), request.get(&text_key)) {
        (Some(contract), None) => Ok(normalize_contract(contract)),
        (None, Some(Value::String(text))) => {
            let label = label_field(request, &format!("{side}_label"), side)?;
            Ok(load_contract(text, label))
        }
        (None, Some(_)) => Err(OpsError::invalid_request(format!(
            "{text_key} must be a string"
        ))),
        _ => Err(OpsError::invalid_request(format!(
            "exactly one of {side} and {text_key} is required"
        ))),
    }
}

/// `main`: the success or format-failure payload.
fn run_main(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let documented = load_side(request, "documented")?;
    let implemented = load_side(request, "implemented")?;
    let result = documented.and_then(|documented| {
        implemented.map(|implemented| lint_contracts(&documented, &implemented))
    });
    into_result(result.map(|violations| {
        json!({
            "ok": violations.is_empty(),
            "violation_count": violations.len(),
            "violations": violations.iter().map(ContractViolation::to_value).collect::<Vec<_>>(),
        })
    }))
}

/// Handle one decoded request. See the crate documentation for the shape.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let request = request
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be a JSON object"))?;
    let op = request
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| OpsError::invalid_request("op must be a string"))?;
    match op {
        "normalize_contract" => {
            let contract = field(request, "contract")?;
            into_result(normalize_contract(contract).map(|contract| contract.to_value()))
        }
        "load_contract" => {
            let text = text_field(request, "text")?;
            let label = label_field(request, "label", "contract")?;
            into_result(load_contract(text, label).map(|contract| contract.to_value()))
        }
        "lint_docs_implementation_contract" => {
            let documented = field(request, "documented")?;
            let implemented = field(request, "implemented")?;
            into_result(
                lint_docs_implementation_contract(documented, implemented).map(|violations| {
                    Value::Array(violations.iter().map(ContractViolation::to_value).collect())
                }),
            )
        }
        "assert_docs_implementation_contract" => {
            let documented = field(request, "documented")?;
            let implemented = field(request, "implemented")?;
            into_result(
                lint_docs_implementation_contract(documented, implemented).map(|violations| {
                    let message = drift_message(&violations);
                    json!({ "drift": message.is_some(), "message": message })
                }),
            )
        }
        "main" => run_main(request),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

/// Handle one request text and return the stdout document and the exit code.
///
/// Parsing and `invalid_request`/`failed` documents follow
/// [`agentmesh_ops_kit::respond`]. A successful handler result keeps exit 0
/// except for the two Python CLI outcomes: the `contract_format` payload exits
/// 2 and a `main` payload with violations exits 1.
#[must_use]
pub fn respond_with_status(input: &str) -> (Value, u8) {
    let (document, code) = agentmesh_ops_kit::respond(input, handle);
    if code != 0 {
        return (document, code);
    }
    if document.get("error_code") == Some(&json!("contract_format")) {
        return (document, EXIT_CONTRACT_FORMAT);
    }
    let has_violations = document
        .get("violation_count")
        .and_then(Value::as_u64)
        .is_some_and(|count| count > 0);
    let code = if has_violations { EXIT_VIOLATIONS } else { 0 };
    (document, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_matches_python() {
        for (value, expected) in [
            (1.5, "1.5"),
            (1.0, "1.0"),
            (100.0, "100.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.5e300, "1.5e+300"),
            (-2.25, "-2.25"),
            (123_456.789, "123456.789"),
        ] {
            assert_eq!(py_float_repr(value), expected);
        }
    }

    #[test]
    fn string_repr_matches_python() {
        assert_eq!(py_str_repr("a"), "'a'");
        assert_eq!(py_str_repr("it's"), "\"it's\"");
        assert_eq!(py_str_repr("it's \"x\""), "'it\\'s \"x\"'");
        assert_eq!(py_str_repr("a\nb\\"), "'a\\nb\\\\'");
        assert_eq!(py_str_repr("\u{1}"), "'\\x01'");
        assert_eq!(py_str_repr("é"), "'é'");
    }

    #[test]
    fn json_syntax_error_is_a_contract_format_payload() {
        let (document, code) = respond_with_status(r#"{"op":"load_contract","text":"{ not json"}"#);
        assert_eq!(code, EXIT_CONTRACT_FORMAT);
        assert_eq!(document["error_code"], "contract_format");
        assert_eq!(document["ok"], false);
    }

    #[test]
    fn unhashable_command_entry_is_a_failed_request() {
        let (document, code) =
            respond_with_status(r#"{"op":"normalize_contract","contract":{"commands":[["x"]]}}"#);
        assert_eq!(code, agentmesh_ops_kit::EXIT_FAILED);
        assert_eq!(document["error"]["kind"], "failed");
    }
}
