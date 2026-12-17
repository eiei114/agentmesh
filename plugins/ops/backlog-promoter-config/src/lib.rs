//! Secret-free AgentMesh Backlog Promoter runtime config loader (unstable).
//!
//! This crate ports `agentmesh_backlog_promoter_config.py`: the constants,
//! `_scan_forbidden`, `load_config` and `default_config_path`. Python remains
//! authoritative until a separate owner decision switches a controller.
//!
//! The crate is pure. It opens no file, runs no command and reaches no network:
//! the request carries the TOML text the vault wrapper already read, and the
//! home directory used for `~` expansion. See `README.md` for the request shape
//! and the recorded differences.

use std::fmt::Write as _;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};
use toml::de::{DeTable, DeValue};
use toml::value::Offset;

/// `SCHEMA_VERSION`.
pub const SCHEMA_VERSION: &str = "agentmesh-backlog-promoter-config.v0";
/// `ALLOWED_AUTHORITY`.
pub const ALLOWED_AUTHORITY: [&str; 4] = ["python", "shadow", "canary", "agentmesh"];
/// `FORBIDDEN_KEYS`.
pub const FORBIDDEN_KEYS: [&str; 18] = [
    "token",
    "api_key",
    "apikey",
    "password",
    "secret",
    "authorization",
    "bearer",
    "multica_token",
    "access_token",
    "refresh_token",
    "private_key",
    "install_path",
    "cache_path",
    "home",
    "plugin_path",
    "command",
    "shell",
    "exec",
];
/// Targets accepted for `pins.current_target`.
pub const ALLOWED_TARGETS: [&str; 3] = [
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
];

const DEFAULT_APP_MANIFEST: &str = "apps/backlog-promoter/agentmesh-app.toml";
const DEFAULT_SIDECAR_SUBDIR: &str = ".pi/tmp/agentmesh/sidecars";
const DEFAULT_SNAPSHOT_SUBDIR: &str = ".pi/tmp/agentmesh/snapshots";

/// Message for a request whose TOML text does not parse.
pub const MSG_INVALID_TOML: &str = "config is not valid TOML";
/// Message for a config value Python would reject with a non-`ConfigError`
/// exception (`AttributeError`, `TypeError`, `ValueError`, `OverflowError`).
pub const MSG_UNEXPECTED_TYPE: &str = "config value has an unexpected type or format";
/// Message when `~` cannot be expanded.
pub const MSG_NO_HOME: &str = "cannot expand `~`: home directory is not available";

/// Why a load did not produce a config.
enum Fail {
    /// Python's `ConfigError`.
    Config(String),
    /// Any other Python exception: reported as a `failed` error.
    Other(&'static str),
}

type Loaded<T> = Result<T, Fail>;

fn config_error<T>(message: impl Into<String>) -> Loaded<T> {
    Err(Fail::Config(message.into()))
}

/// Dispatch one request.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(OpsError::invalid_request("request must be a JSON object"));
    };
    let op = match request.get("op") {
        Some(Value::String(op)) => op.as_str(),
        _ => return Err(OpsError::invalid_request("op must be a string")),
    };
    match op {
        "load_config" => op_load_config(&request),
        "default_config_path" => op_default_config_path(&request),
        other => Err(OpsError::invalid_request(format!("unknown op: {other}"))),
    }
}

fn required_string<'a>(request: &'a Map<String, Value>, field: &str) -> Result<&'a str, OpsError> {
    match request.get(field) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(OpsError::invalid_request(format!(
            "{field} must be a string"
        ))),
    }
}

fn op_default_config_path(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let vault_root = required_string(request, "vault_root")?;
    let path = Pp::parse(vault_root)
        .join(&Pp::parse(
            "4_Project/Multica-Agent-Strategy/Config/agentmesh-backlog-promoter.toml",
        ))
        .render();
    Ok(json!({ "path": path }))
}

fn op_load_config(request: &Map<String, Value>) -> Result<Value, OpsError> {
    let text = required_string(request, "toml_text")?;
    let home = match request.get("home") {
        None | Some(Value::Null) => None,
        Some(Value::String(home)) => Some(home.as_str()),
        Some(_) => return Err(OpsError::invalid_request("home must be a string")),
    };
    let document = parse_toml(text)?;
    match load_config(&document, home) {
        Ok(config) => Ok(json!({ "ok": true, "config": config })),
        Err(Fail::Config(message)) => {
            Ok(json!({ "ok": false, "error": { "type": "ConfigError", "message": message } }))
        }
        Err(Fail::Other(message)) => Err(OpsError::failed(message)),
    }
}

// ---------------------------------------------------------------------------
// TOML values with Python semantics
// ---------------------------------------------------------------------------

/// A decoded TOML value. Tables keep source order, like Python's `dict`.
enum V {
    Str(String),
    Int(i128),
    Float(f64),
    Bool(bool),
    /// Python `str()` of the datetime, date or time.
    Datetime(String),
    Array(Vec<V>),
    Table(Vec<(String, V)>),
}

type Table = [(String, V)];

fn parse_toml(text: &str) -> Result<Vec<(String, V)>, OpsError> {
    let parsed = DeTable::parse(text).map_err(|_| OpsError::failed(MSG_INVALID_TOML))?;
    convert_table(parsed.get_ref())
}

fn convert_table(table: &DeTable<'_>) -> Result<Vec<(String, V)>, OpsError> {
    let mut entries: Vec<(usize, String, V)> = Vec::new();
    for (key, value) in table.iter() {
        entries.push((
            key.span().start,
            key.get_ref().to_string(),
            convert_value(value.get_ref())?,
        ));
    }
    entries.sort_by_key(|(start, _, _)| *start);
    Ok(entries
        .into_iter()
        .map(|(_, key, value)| (key, value))
        .collect())
}

fn convert_value(value: &DeValue<'_>) -> Result<V, OpsError> {
    Ok(match value {
        DeValue::String(text) => V::Str(text.to_string()),
        DeValue::Integer(integer) => {
            let digits: String = integer.as_str().chars().filter(|c| *c != '_').collect();
            let parsed = i128::from_str_radix(&digits, integer.radix())
                .map_err(|_| OpsError::failed(MSG_INVALID_TOML))?;
            V::Int(parsed)
        }
        DeValue::Float(float) => {
            let digits: String = float.as_str().chars().filter(|c| *c != '_').collect();
            let parsed = digits
                .parse::<f64>()
                .map_err(|_| OpsError::failed(MSG_INVALID_TOML))?;
            V::Float(parsed)
        }
        DeValue::Boolean(flag) => V::Bool(*flag),
        DeValue::Datetime(datetime) => V::Datetime(py_datetime_str(datetime)),
        DeValue::Array(array) => {
            let mut items = Vec::new();
            for item in array.iter() {
                items.push(convert_value(item.get_ref())?);
            }
            V::Array(items)
        }
        DeValue::Table(table) => V::Table(convert_table(table)?),
    })
}

/// Python's `str()` of the `datetime`, `date` or `time` that `tomllib` builds.
fn py_datetime_str(datetime: &toml::value::Datetime) -> String {
    let mut out = String::new();
    if let Some(date) = &datetime.date {
        let _ = write!(out, "{:04}-{:02}-{:02}", date.year, date.month, date.day);
    }
    if let Some(time) = &datetime.time {
        if datetime.date.is_some() {
            out.push(' ');
        }
        let _ = write!(
            out,
            "{:02}:{:02}:{:02}",
            time.hour,
            time.minute,
            time.second.unwrap_or(0)
        );
        let micros = time.nanosecond.unwrap_or(0) / 1000;
        if micros != 0 {
            let _ = write!(out, ".{micros:06}");
        }
    }
    match &datetime.offset {
        Some(Offset::Z) => out.push_str("+00:00"),
        Some(Offset::Custom { minutes }) => {
            let sign = if *minutes < 0 { '-' } else { '+' };
            let total = minutes.unsigned_abs();
            let _ = write!(out, "{sign}{:02}:{:02}", total / 60, total % 60);
        }
        None => {}
    }
    out
}

fn get<'a>(table: &'a Table, key: &str) -> Option<&'a V> {
    table.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// Python truthiness of a decoded TOML value.
fn truthy(value: &V) -> bool {
    match value {
        V::Str(text) => !text.is_empty(),
        V::Int(number) => *number != 0,
        V::Float(number) => *number != 0.0,
        V::Bool(flag) => *flag,
        V::Datetime(_) => true,
        V::Array(items) => !items.is_empty(),
        V::Table(entries) => !entries.is_empty(),
    }
}

/// `bool(table.get(key, default))`.
fn bool_or(table: &Table, key: &str, default: bool) -> bool {
    get(table, key).map_or(default, truthy)
}

/// `str(table.get(key) or default)`.
fn str_or(table: &Table, key: &str, default: &str) -> String {
    match get(table, key) {
        Some(value) if truthy(value) => py_str(value),
        _ => default.to_owned(),
    }
}

/// Python `str(value)`.
fn py_str(value: &V) -> String {
    match value {
        V::Str(text) => text.clone(),
        V::Datetime(text) => text.clone(),
        other => py_repr(other),
    }
}

/// Python `repr(value)`.
fn py_repr(value: &V) -> String {
    match value {
        V::Str(text) => py_repr_str(text),
        V::Int(number) => number.to_string(),
        V::Float(number) => py_float_repr(*number),
        V::Bool(true) => "True".to_owned(),
        V::Bool(false) => "False".to_owned(),
        V::Datetime(text) => text.clone(),
        V::Array(items) => {
            let inner: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", inner.join(", "))
        }
        V::Table(entries) => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr_str(key), py_repr(value)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
    }
}

fn is_py_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    !(c.is_control()
        || c.is_whitespace()
        || matches!(
            c,
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
        ))
}

/// Python `repr(str)`.
fn py_repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c if is_py_printable(c) && !c.is_ascii() => out.push(c),
            c => {
                let code = u32::from(c);
                if code <= 0xff {
                    let _ = write!(out, "\\x{code:02x}");
                } else if code <= 0xffff {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let _ = write!(out, "\\U{code:08x}");
                }
            }
        }
    }
    out.push(quote);
    out
}

/// Python `repr(float)`.
fn py_float_repr(number: f64) -> String {
    if number.is_nan() {
        return "nan".to_owned();
    }
    if number.is_infinite() {
        return if number < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    if number == 0.0 {
        return if number.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let scientific = format!("{number:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let sign = if negative { "-" } else { "" };
    if (-4..16).contains(&exponent) {
        if exponent >= 0 {
            let split = usize::try_from(exponent).unwrap_or(0) + 1;
            if digits.len() <= split {
                format!("{sign}{digits}{}.0", "0".repeat(split - digits.len()))
            } else {
                format!("{sign}{}.{}", &digits[..split], &digits[split..])
            }
        } else {
            let zeros = "0".repeat(usize::try_from(-exponent - 1).unwrap_or(0));
            format!("{sign}0.{zeros}{digits}")
        }
    } else {
        let head = &digits[..1];
        let tail = &digits[1..];
        let fraction = if tail.is_empty() {
            String::new()
        } else {
            format!(".{tail}")
        };
        let exp_sign = if exponent < 0 { '-' } else { '+' };
        format!("{sign}{head}{fraction}e{exp_sign}{:02}", exponent.abs())
    }
}

/// Python `str.isspace()` for one character.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `str.strip()`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// Python `int(value)` over the decoded value.
fn py_int(value: &V) -> Loaded<i128> {
    match value {
        V::Int(number) => Ok(*number),
        V::Bool(flag) => Ok(i128::from(*flag)),
        V::Float(number) if number.is_finite() => Ok(number.trunc() as i128),
        V::Str(text) => parse_py_int(text).ok_or(Fail::Other(MSG_UNEXPECTED_TYPE)),
        _ => Err(Fail::Other(MSG_UNEXPECTED_TYPE)),
    }
}

/// Python `int(str)`: optional sign, ASCII digits with single inner
/// underscores, surrounding whitespace ignored. Beyond `i128` it saturates.
fn parse_py_int(text: &str) -> Option<i128> {
    let text = py_strip(text);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_underscore = false;
    for c in digits.chars() {
        if c == '_' {
            if previous_underscore {
                return None;
            }
            previous_underscore = true;
            continue;
        }
        previous_underscore = false;
        let digit = i128::from(c.to_digit(10).filter(|_| c.is_ascii_digit())?);
        value = value.saturating_mul(10).saturating_add(digit);
    }
    Some(if negative { -value } else { value })
}

// ---------------------------------------------------------------------------
// pathlib.PurePosixPath
// ---------------------------------------------------------------------------

/// The parts of `PurePosixPath` the loader uses: parse, `.parts`,
/// `is_absolute`, `/` and `str()`.
#[derive(Clone)]
struct Pp {
    root: &'static str,
    parts: Vec<String>,
}

impl Pp {
    fn parse(text: &str) -> Self {
        let leading = text.chars().take_while(|c| *c == '/').count();
        let root = match leading {
            0 => "",
            2 => "//",
            _ => "/",
        };
        let parts = text
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_owned)
            .collect();
        Self { root, parts }
    }

    fn is_absolute(&self) -> bool {
        !self.root.is_empty()
    }

    fn has_parent_part(&self) -> bool {
        self.parts.iter().any(|part| part == "..")
    }

    fn join(&self, other: &Pp) -> Pp {
        if other.is_absolute() {
            return other.clone();
        }
        let mut parts = self.parts.clone();
        parts.extend(other.parts.iter().cloned());
        Pp {
            root: self.root,
            parts,
        }
    }

    fn render(&self) -> String {
        if self.root.is_empty() && self.parts.is_empty() {
            return ".".to_owned();
        }
        format!("{}{}", self.root, self.parts.join("/"))
    }

    /// `Path.expanduser()` with the home directory supplied by the request.
    fn expanduser(self, home: Option<&str>) -> Loaded<Pp> {
        if self.is_absolute() || !self.parts.first().is_some_and(|p| p.starts_with('~')) {
            return Ok(self);
        }
        if self.parts[0] != "~" {
            return Err(Fail::Other(MSG_NO_HOME));
        }
        let home = home.ok_or(Fail::Other(MSG_NO_HOME))?;
        let trimmed = home.trim_end_matches('/');
        let home = Pp::parse(if trimmed.is_empty() { "/" } else { trimmed });
        let mut parts = home.parts;
        parts.extend(self.parts.into_iter().skip(1));
        Ok(Pp {
            root: home.root,
            parts,
        })
    }
}

// ---------------------------------------------------------------------------
// The loader
// ---------------------------------------------------------------------------

/// `_scan_forbidden` over a table, in insertion order.
fn scan_table(entries: &Table, prefix: &str) -> Loaded<()> {
    for (key, child) in entries {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let lowered = key.to_lowercase();
        if FORBIDDEN_KEYS.contains(&lowered.as_str())
            || ["token", "secret", "password"]
                .iter()
                .any(|needle| lowered.contains(needle))
        {
            return config_error(format!(
                "forbidden config key `{path}` (secret/path/shell fields rejected)"
            ));
        }
        scan_forbidden(child, &path)?;
    }
    Ok(())
}

/// `_scan_forbidden` over any value.
fn scan_forbidden(value: &V, prefix: &str) -> Loaded<()> {
    match value {
        V::Table(entries) => scan_table(entries, prefix),
        V::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                scan_forbidden(child, &format!("{prefix}[{index}]"))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// How `data.get(key) or {}` reads when the value is then used as a table.
enum Section<'a> {
    Table(&'a Table),
    /// A truthy value that is not a table.
    NotATable,
}

fn section<'a>(table: &'a Table, key: &str) -> Section<'a> {
    match get(table, key) {
        None => Section::Table(&[]),
        Some(value) if !truthy(value) => Section::Table(&[]),
        Some(V::Table(entries)) => Section::Table(entries),
        Some(_) => Section::NotATable,
    }
}

fn is_hex_of(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn load_config(data: &Table, home: Option<&str>) -> Loaded<Value> {
    scan_table(data, "")?;

    let schema = str_or(data, "schema_version", "");
    if schema != SCHEMA_VERSION {
        return config_error(format!(
            "unsupported schema_version: {} (expected {SCHEMA_VERSION})",
            py_repr_str(&schema)
        ));
    }

    let authority = py_strip(&str_or(data, "authority_mode", "python")).to_owned();
    if !ALLOWED_AUTHORITY.contains(&authority.as_str()) {
        return config_error(format!("unsupported authority_mode: {authority}"));
    }

    let pins = section(data, "pins");
    let paths = section(data, "paths");
    let shadow = section(data, "shadow");
    let canary = section(data, "canary");
    let (Section::Table(pins), Section::Table(paths)) = (pins, paths) else {
        return config_error("pins/paths must be tables");
    };

    let tag = py_strip(&str_or(pins, "current_tag", "")).to_owned();
    let commit = py_strip(&str_or(pins, "current_commit_sha", "")).to_lowercase();
    let target = py_strip(&str_or(pins, "current_target", "")).to_owned();
    let digest = py_strip(&str_or(pins, "current_release_manifest_sha256", "")).to_lowercase();
    let previous = py_strip(&str_or(pins, "previous_tag", "")).to_owned();

    if !tag.starts_with('v') && !tag.starts_with("agentmesh-") {
        return config_error("pins.current_tag must start with v or agentmesh-");
    }
    if !is_hex_of(&commit, 40) {
        return config_error("pins.current_commit_sha must be 40-char lowercase hex");
    }
    if !ALLOWED_TARGETS.contains(&target.as_str()) {
        return config_error(format!("unsupported pins.current_target: {target}"));
    }
    if !is_hex_of(&digest, 64) {
        return config_error("pins.current_release_manifest_sha256 must be 64-char lowercase hex");
    }

    // `str(Path(...))` is never empty (an empty path renders as "."), so the
    // `paths.agentmesh_root is required` branch of the Python is unreachable.
    let agentmesh_root = Pp::parse(&str_or(paths, "agentmesh_root", "")).expanduser(home)?;
    let app_rel = str_or(paths, "app_manifest", DEFAULT_APP_MANIFEST);
    let pin_rel = str_or(paths, "pin_file", "");
    if pin_rel.is_empty() {
        return config_error("paths.pin_file is required");
    }
    let app_path = Pp::parse(&app_rel);
    let pin_path = Pp::parse(&pin_rel);
    if app_path.is_absolute() || pin_path.is_absolute() {
        return config_error("app_manifest/pin_file must be relative to agentmesh_root");
    }
    if app_path.has_parent_part() || pin_path.has_parent_part() {
        return config_error("app_manifest/pin_file must not contain '..'");
    }

    let Section::Table(canary) = canary else {
        return Err(Fail::Other(MSG_UNEXPECTED_TYPE));
    };
    let project_keys: Vec<String> = match get(canary, "project_keys") {
        Some(value) if truthy(value) => match value {
            V::Array(items) => {
                let mut keys = Vec::new();
                for item in items {
                    let V::Str(key) = item else {
                        return config_error("canary.project_keys must be a list of strings");
                    };
                    keys.push(key.clone());
                }
                keys
            }
            _ => return config_error("canary.project_keys must be a list of strings"),
        },
        _ => Vec::new(),
    };

    let max_promos = match get(canary, "max_normal_promotions_per_run") {
        Some(value) if truthy(value) => py_int(value)?,
        _ => 1,
    };
    if !(0..=20).contains(&max_promos) {
        return config_error("canary.max_normal_promotions_per_run out of range");
    }

    let Section::Table(shadow) = shadow else {
        return Err(Fail::Other(MSG_UNEXPECTED_TYPE));
    };
    let shadow_enabled = bool_or(data, "shadow_enabled", false);
    let prefer_app_run = bool_or(shadow, "prefer_app_run", true);
    let allow_snapshot_fallback = bool_or(shadow, "allow_select_snapshot_fallback", true);

    let dual_run_enabled =
        shadow_enabled || ["shadow", "canary", "agentmesh"].contains(&authority.as_str());

    Ok(json!({
        "schema_version": schema,
        "authority_mode": authority,
        "shadow_enabled": shadow_enabled,
        "current_tag": tag,
        "current_commit_sha": commit,
        "current_target": target,
        "current_release_manifest_sha256": digest,
        "previous_tag": previous,
        "agentmesh_root": agentmesh_root.render(),
        "app_manifest": agentmesh_root.join(&app_path).render(),
        "pin_file": agentmesh_root.join(&pin_path).render(),
        "agentmesh_cli": py_strip(&str_or(paths, "agentmesh_cli", "")),
        "prefer_app_run": prefer_app_run,
        "allow_select_snapshot_fallback": allow_snapshot_fallback,
        "sidecar_subdir": str_or(shadow, "sidecar_subdir", DEFAULT_SIDECAR_SUBDIR),
        "snapshot_subdir": str_or(shadow, "snapshot_subdir", DEFAULT_SNAPSHOT_SUBDIR),
        "canary_project_keys": project_keys,
        "max_normal_promotions_per_run": i64::try_from(max_promos).unwrap_or(0),
        "dual_run_enabled": dual_run_enabled,
    }))
}
