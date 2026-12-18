//! Port of the deterministic decisions in the vault's `intake-gate.py`.
//!
//! The crate evaluates explicit inputs only: the Multica and GitHub reads, the
//! write outcomes and the clock all arrive in the request. It never calls
//! Multica, GitHub or Autopilot, never touches a state file and never reads the
//! clock. See `README.md` for the request shapes.

use std::collections::{BTreeMap, BTreeSet};

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

type Obj = Map<String, Value>;

const DEFAULT_PREFIX: &str = "V2 intake - ";

// ---- failures -------------------------------------------------------------

/// A scripted read or write failure (Python's `RuntimeError`) or a rejected request.
enum Fail {
    Runtime(String),
    Invalid(OpsError),
}

impl From<OpsError> for Fail {
    fn from(err: OpsError) -> Self {
        Self::Invalid(err)
    }
}

fn invalid(message: impl Into<String>) -> Fail {
    Fail::Invalid(OpsError::invalid_request(message))
}

fn bad(message: impl Into<String>) -> OpsError {
    OpsError::invalid_request(message)
}

// ---- Python value helpers ---------------------------------------------------

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `str()` of a scalar JSON value; containers are best effort.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Python `str(value or "")`.
fn str_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(v) if truthy(v) => py_str(v),
        _ => String::new(),
    }
}

/// `str(exc)[:200]`.
fn cut200(text: &str) -> String {
    text.chars().take(200).collect()
}

fn get_obj(map: &Obj, key: &str) -> Result<Obj, OpsError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(Obj::new()),
        Some(Value::Object(o)) => Ok(o.clone()),
        Some(_) => Err(bad(format!("{key} must be an object"))),
    }
}

// ---- ISO 8601 timestamps ---------------------------------------------------

const MICROS_PER_SECOND: i128 = 1_000_000;

#[derive(Clone, Copy)]
struct Stamp {
    /// Microseconds since the Unix epoch, UTC.
    micros: i128,
    /// UTC offset in seconds.
    offset: i64,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn digits(chars: &[char], at: usize, n: usize) -> Option<i64> {
    let slice = chars.get(at..at + n)?;
    if !slice.iter().all(char::is_ascii_digit) {
        return None;
    }
    slice.iter().collect::<String>().parse().ok()
}

/// Parse a timezone-aware extended ISO 8601 timestamp (`datetime.fromisoformat`
/// for the `YYYY-MM-DDTHH:MM[:SS[.ffffff]]+HH:MM` family). A timestamp without
/// an offset returns `None`, as it never compares with an aware `now`.
fn parse_iso(text: &str) -> Option<Stamp> {
    let c: Vec<char> = text.chars().collect();
    let (year, month, day) = (digits(&c, 0, 4)?, digits(&c, 5, 2)?, digits(&c, 8, 2)?);
    if c.get(4) != Some(&'-') || c.get(7) != Some(&'-') {
        return None;
    }
    if !(1..=12).contains(&month) || day < 1 || day > month_days(year, month) || year < 1 {
        return None;
    }
    if !matches!(c.get(10), Some('T' | 't' | ' ')) {
        return None;
    }
    let hour = digits(&c, 11, 2)?;
    let mut at = 13;
    let (mut minute, mut second, mut micro) = (0, 0, 0);
    if c.get(at) == Some(&':') {
        minute = digits(&c, at + 1, 2)?;
        at += 3;
        if c.get(at) == Some(&':') {
            second = digits(&c, at + 1, 2)?;
            at += 3;
            if matches!(c.get(at), Some('.' | ',')) {
                at += 1;
                let start = at;
                while c.get(at).is_some_and(char::is_ascii_digit) {
                    at += 1;
                }
                if at == start {
                    return None;
                }
                let frac: String = c[start..at].iter().take(6).collect();
                micro = format!("{frac:0<6}").parse().ok()?;
            }
        }
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let offset = match c.get(at) {
        Some('Z' | 'z') if at + 1 == c.len() => 0,
        Some(sign @ ('+' | '-')) => {
            let oh = digits(&c, at + 1, 2)?;
            let mut om = 0;
            let mut os = 0;
            let mut end = at + 3;
            if c.get(end) == Some(&':') {
                om = digits(&c, end + 1, 2)?;
                end += 3;
                if c.get(end) == Some(&':') {
                    os = digits(&c, end + 1, 2)?;
                    end += 3;
                }
            }
            if end != c.len() || oh > 23 || om > 59 || os > 59 {
                return None;
            }
            let magnitude = oh * 3600 + om * 60 + os;
            if *sign == '-' {
                -magnitude
            } else {
                magnitude
            }
        }
        _ => return None,
    };
    let local_seconds =
        days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    Some(Stamp {
        micros: i128::from(local_seconds - offset) * MICROS_PER_SECOND + i128::from(micro),
        offset,
    })
}

/// `datetime.isoformat()` of an aware timestamp.
fn format_iso(stamp: Stamp) -> String {
    let local = stamp.micros + i128::from(stamp.offset) * MICROS_PER_SECOND;
    let seconds = i64::try_from(local.div_euclid(MICROS_PER_SECOND)).unwrap_or(0);
    let micro = local.rem_euclid(MICROS_PER_SECOND);
    let (y, m, d) = civil_from_days(seconds.div_euclid(86_400));
    let in_day = seconds.rem_euclid(86_400);
    let mut out = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    );
    if micro != 0 {
        out.push_str(&format!(".{micro:06}"));
    }
    let sign = if stamp.offset < 0 { '-' } else { '+' };
    let off = stamp.offset.abs();
    out.push_str(&format!("{sign}{:02}:{:02}", off / 3600, off % 3600 / 60));
    if off % 60 != 0 {
        out.push_str(&format!(":{:02}", off % 60));
    }
    out
}

// ---- pure helpers ------------------------------------------------------------

/// `repo_name`: lowercased `owner/repo` of a GitHub URL, or `None`.
///
/// Mirrors `github\.com[/:]([^/\s]+)/([^/\s#?]+?)(?:\.git)?/?$` (case-insensitive)
/// applied with `re.search` to the stripped text.
pub fn repo_name(url: &Value) -> Option<String> {
    let text = str_or_empty(Some(url));
    let chars: Vec<char> = text.trim().chars().collect();
    let host: Vec<char> = "github.com".chars().collect();
    for start in 0..chars.len() {
        let Some(window) = chars.get(start..start + host.len()) else {
            break;
        };
        if !window
            .iter()
            .zip(&host)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            continue;
        }
        if let Some(name) = match_repo(&chars[start + host.len()..]) {
            return Some(name.to_lowercase());
        }
    }
    None
}

fn match_repo(rest: &[char]) -> Option<String> {
    if !matches!(rest.first(), Some('/' | ':')) {
        return None;
    }
    let rest = &rest[1..];
    let owner_len = rest
        .iter()
        .take_while(|c| **c != '/' && !c.is_whitespace())
        .count();
    if owner_len == 0 || rest.get(owner_len) != Some(&'/') {
        return None;
    }
    let owner: String = rest[..owner_len].iter().collect();
    let tail = &rest[owner_len + 1..];
    let run = tail
        .iter()
        .take_while(|c| !matches!(**c, '/' | '#' | '?') && !c.is_whitespace())
        .count();
    for len in 1..=run {
        let after: String = tail[len..].iter().collect();
        let lowered = after.to_ascii_lowercase();
        if matches!(lowered.as_str(), "" | "/" | ".git" | ".git/") {
            let repo: String = tail[..len].iter().collect();
            return Some(format!("{owner}/{repo}"));
        }
    }
    None
}

/// `rows`: unwrap a dict by `key` or accept a list; keep only object entries.
pub fn rows(value: &Value, key: &str) -> Vec<Obj> {
    let inner = match value {
        Value::Object(o) => o.get(key).unwrap_or(&Value::Null),
        other => other,
    };
    match inner {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_object().cloned())
            .collect(),
        _ => Vec::new(),
    }
}

struct Cfg {
    enabled: bool,
    prefix: String,
    authors: Vec<String>,
    cache_hours: f64,
    max_changes: f64,
}

fn number_of(cfg: &Obj, key: &str, default: f64) -> Result<f64, OpsError> {
    match cfg.get(key) {
        None => Ok(default),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(default)),
        Some(Value::Bool(b)) => Ok(f64::from(u8::from(*b))),
        Some(_) => Err(bad(format!("cfg.{key} must be a number"))),
    }
}

impl Cfg {
    fn parse(cfg: &Obj) -> Result<Self, OpsError> {
        let prefix = match cfg.get("title_prefix") {
            None => DEFAULT_PREFIX.to_owned(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => return Err(bad("cfg.title_prefix must be a string")),
        };
        let authors = match cfg.get("dependency_pr_authors") {
            None => vec!["app/dependabot".to_owned()],
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Value::String(s) => Ok(s.clone()),
                    _ => Err(bad("cfg.dependency_pr_authors must hold strings")),
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(bad("cfg.dependency_pr_authors must be an array")),
        };
        Ok(Self {
            enabled: cfg.get("enabled").is_none_or(truthy),
            prefix,
            authors,
            cache_hours: number_of(cfg, "repo_cache_hours", 24.0)?,
            max_changes: number_of(cfg, "max_changes_per_run", 60.0)?.trunc(),
        })
    }
}

/// `intakes` filtering: title starts with the prefix and `project_id` is truthy.
fn filter_intakes(found: Vec<Obj>, prefix: &str) -> Vec<Obj> {
    found
        .into_iter()
        .filter(|a| {
            str_or_empty(a.get("title")).starts_with(prefix)
                && a.get("project_id").is_some_and(truthy)
        })
        .collect()
}

/// Open/closed decision `why_open`, with Python's exact check order.
pub fn why_open(
    backlog: Option<&BTreeSet<String>>,
    project_id: &str,
    key: &str,
    maintenance: &Obj,
    repos: Option<&[String]>,
    deps: Option<&BTreeSet<String>>,
) -> Option<&'static str> {
    let Some(backlog) = backlog else {
        return Some("backlog_unreadable");
    };
    if backlog.contains(project_id) {
        return Some("backlog");
    }
    if agentmesh_ops_pi_maintenance_policy::weekly_dependabot(
        &Value::String(key.to_owned()),
        maintenance,
    ) {
        return None;
    }
    let Some(names) = repos else {
        return Some("repo_unreadable");
    };
    if !names.is_empty() && deps.is_none() {
        return Some("dependency_unreadable");
    }
    if let Some(deps) = deps {
        if names.iter().any(|name| deps.contains(name)) {
            return Some("dependency_pr");
        }
    }
    None
}

// ---- scripted environment ----------------------------------------------------

/// The fake Multica and GitHub the request describes. Every call is logged in
/// the order Python makes it.
struct Env {
    calls: Vec<Value>,
    reads: Obj,
    live: BTreeMap<String, Vec<Obj>>,
    scripts: Obj,
    list_errors: Obj,
    pending: BTreeSet<String>,
    backlog_page: usize,
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_owned()).collect()
}

impl Env {
    fn from_request(request: &Obj) -> Result<Self, OpsError> {
        let mut live = BTreeMap::new();
        for (autopilot, list) in get_obj(request, "triggers")? {
            let Value::Array(items) = list else {
                return Err(bad("triggers values must be arrays"));
            };
            let mut triggers = Vec::new();
            for item in items {
                let Value::Object(trigger) = item else {
                    return Err(bad("triggers must be objects"));
                };
                if !trigger.get("id").is_some_and(Value::is_string) {
                    return Err(bad("every trigger needs a string id"));
                }
                triggers.push(trigger);
            }
            live.insert(autopilot, triggers);
        }
        Ok(Self {
            calls: Vec::new(),
            reads: get_obj(request, "reads")?,
            live,
            scripts: get_obj(request, "trigger_scripts")?,
            list_errors: get_obj(request, "trigger_list_errors")?,
            pending: BTreeSet::new(),
            backlog_page: 0,
        })
    }

    fn log(&mut self, tool: &str, parts: &[String]) {
        self.calls.push(json!({ "tool": tool, "argv": parts }));
    }

    fn unwrap_response(response: &Value) -> Result<Value, Fail> {
        let Some(map) = response.as_object() else {
            return Err(invalid(
                "a scripted read must be {\"ok\": ...} or {\"error\": ...}",
            ));
        };
        if let Some(Value::String(message)) = map.get("error") {
            return Err(Fail::Runtime(message.clone()));
        }
        map.get("ok")
            .cloned()
            .ok_or_else(|| invalid("a scripted read must be {\"ok\": ...} or {\"error\": ...}"))
    }

    fn autopilot_list(&mut self) -> Result<Value, Fail> {
        self.log("api", &argv(&["autopilot", "list", "--output", "json"]));
        let response = self
            .reads
            .get("autopilots")
            .cloned()
            .ok_or_else(|| invalid("reads.autopilots is not scripted"))?;
        Self::unwrap_response(&response)
    }

    fn issue_list(&mut self, offset: usize) -> Result<Value, Fail> {
        self.log(
            "api",
            &argv(&[
                "issue",
                "list",
                "--status",
                "backlog",
                "--limit",
                "100",
                "--offset",
                &offset.to_string(),
                "--output",
                "json",
                "--fields",
                "id,project_id,assignee_type",
            ]),
        );
        let page = self.backlog_page;
        self.backlog_page += 1;
        let response = self
            .reads
            .get("backlog_pages")
            .and_then(Value::as_array)
            .and_then(|pages| pages.get(page))
            .cloned()
            .ok_or_else(|| invalid(format!("reads.backlog_pages[{page}] is not scripted")))?;
        Self::unwrap_response(&response)
    }

    fn resource_list(&mut self, project_id: &str) -> Result<Value, Fail> {
        self.log(
            "api",
            &argv(&[
                "project", "resource", "list", project_id, "--output", "json",
            ]),
        );
        let response = self
            .reads
            .get("resources")
            .and_then(|r| r.get(project_id))
            .cloned()
            .ok_or_else(|| invalid(format!("reads.resources.{project_id} is not scripted")))?;
        Self::unwrap_response(&response)
    }

    fn search_prs(&mut self, owner: &str, author: &str) -> Result<Value, Fail> {
        self.log(
            "gh",
            &argv(&[
                "search",
                "prs",
                "--owner",
                owner,
                "--state",
                "open",
                "--author",
                author,
                "--limit",
                "200",
                "--json",
                "repository",
            ]),
        );
        let response = self
            .reads
            .get("dependency_searches")
            .and_then(|r| r.get(owner))
            .and_then(|r| r.get(author))
            .cloned()
            .ok_or_else(|| {
                invalid(format!(
                    "reads.dependency_searches.{owner}.{author} is not scripted"
                ))
            })?;
        Self::unwrap_response(&response)
    }

    fn script(&self, trigger_id: &str) -> Obj {
        self.scripts
            .get(trigger_id)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn trigger_list(&mut self, autopilot: &str) -> Result<Vec<Obj>, Fail> {
        self.log(
            "api",
            &argv(&["autopilot", "trigger-list", autopilot, "--output", "json"]),
        );
        if let Some(message) = self.list_errors.get(autopilot) {
            return Err(Fail::Runtime(py_str(message)));
        }
        let live = self
            .live
            .get(autopilot)
            .cloned()
            .ok_or_else(|| invalid(format!("triggers.{autopilot} is not scripted")))?;
        for trigger in &live {
            let id = py_str(&trigger["id"]);
            if self.pending.contains(&id) {
                if let Some(Value::String(message)) = self.script(&id).get("readback_error") {
                    self.pending.remove(&id);
                    return Err(Fail::Runtime(message.clone()));
                }
            }
        }
        let mut view = Vec::new();
        for trigger in live {
            let id = py_str(&trigger["id"]);
            if self.pending.remove(&id) {
                let script = self.script(&id);
                if script.get("readback_missing").is_some_and(truthy) {
                    if let Some(list) = self.live.get_mut(autopilot) {
                        list.retain(|t| py_str(&t["id"]) != id);
                    }
                    continue;
                }
                let mut shown = trigger;
                for (from, to) in [
                    ("readback_cron_expression", "cron_expression"),
                    ("readback_timezone", "timezone"),
                ] {
                    if let Some(value) = script.get(from) {
                        shown.insert(to.to_owned(), value.clone());
                    }
                }
                view.push(shown);
            } else {
                view.push(trigger);
            }
        }
        Ok(view)
    }

    fn trigger_update(
        &mut self,
        autopilot: &str,
        trigger_id: &str,
        enabled: bool,
        cron: Option<(&str, &str)>,
    ) -> Result<(), Fail> {
        let flag = if enabled {
            "--enabled=true"
        } else {
            "--enabled=false"
        };
        let mut parts = argv(&["autopilot", "trigger-update", autopilot, trigger_id, flag]);
        if let Some((expression, timezone)) = cron {
            parts.extend(argv(&["--cron", expression, "--timezone", timezone]));
        }
        parts.extend(argv(&["--output", "json"]));
        self.log("api", &parts);
        let script = self.script(trigger_id);
        let key = if cron.is_some() {
            "cron_update_error"
        } else {
            "update_error"
        };
        if let Some(Value::String(message)) = script.get(key) {
            return Err(Fail::Runtime(message.clone()));
        }
        let applies = script.get("update_applies").is_none_or(truthy);
        let trigger = self
            .live
            .get_mut(autopilot)
            .and_then(|list| list.iter_mut().find(|t| py_str(&t["id"]) == trigger_id))
            .ok_or_else(|| invalid(format!("unknown trigger {trigger_id} on {autopilot}")))?;
        if applies {
            trigger.insert("enabled".to_owned(), Value::Bool(enabled));
        }
        if cron.is_none() {
            self.pending.insert(trigger_id.to_owned());
        }
        Ok(())
    }
}

// ---- the gate -----------------------------------------------------------------

struct Gate {
    env: Env,
    cfg: Cfg,
    state: Obj,
    now: Stamp,
    maintenance: Obj,
    changes: f64,
}

impl Gate {
    fn gated(&mut self) -> &mut Obj {
        self.state
            .get_mut("gated")
            .and_then(Value::as_object_mut)
            .expect("gated is initialised")
    }

    fn repos_cache(&mut self) -> &mut Obj {
        self.state
            .get_mut("repos")
            .and_then(Value::as_object_mut)
            .expect("repos is initialised")
    }

    fn now_iso(&self) -> String {
        format_iso(self.now)
    }

    fn intakes(&mut self) -> Result<Vec<Obj>, Fail> {
        let found = rows(&self.env.autopilot_list()?, "autopilots");
        Ok(filter_intakes(found, &self.cfg.prefix))
    }

    fn backlog_projects(&mut self) -> Result<Option<BTreeSet<String>>, Fail> {
        let mut open = BTreeSet::new();
        let mut offset = 0;
        loop {
            let page = match self.env.issue_list(offset) {
                Ok(page) => page,
                Err(Fail::Runtime(_)) => return Ok(None),
                Err(other) => return Err(other),
            };
            let items = rows(&page, "issues");
            for issue in &items {
                let project = issue.get("project_id");
                if project.is_some_and(truthy)
                    && issue.get("assignee_type") != Some(&json!("member"))
                {
                    open.insert(py_str(project.unwrap_or(&Value::Null)));
                }
            }
            let more = page
                .as_object()
                .and_then(|p| p.get("has_more"))
                .is_some_and(truthy);
            if !more || items.is_empty() {
                return Ok(Some(open));
            }
            offset += items.len();
        }
    }

    fn cached_repos(&self, project_id: &str) -> Option<Vec<String>> {
        let cached = self.state.get("repos")?.get(project_id)?.as_object()?;
        let at = parse_iso(cached.get("at")?.as_str()?)?;
        let ttl = (self.cfg.cache_hours * 3_600_000_000.0).round_ties_even();
        #[allow(clippy::cast_precision_loss)]
        let age = (self.now.micros - at.micros) as f64;
        if age >= ttl {
            return None;
        }
        match cached.get("repos")? {
            Value::Array(items) => Some(items.iter().map(py_str).collect()),
            Value::String(s) => Some(s.chars().map(String::from).collect()),
            Value::Object(o) => Some(o.keys().cloned().collect()),
            _ => None,
        }
    }

    fn project_repos(&mut self, project_id: &str) -> Result<Option<Vec<String>>, Fail> {
        if let Some(repos) = self.cached_repos(project_id) {
            return Ok(Some(repos));
        }
        let resources = match self.env.resource_list(project_id) {
            Ok(value) => rows(&value, "resources"),
            Err(Fail::Runtime(_)) => return Ok(None),
            Err(other) => return Err(other),
        };
        let repos: BTreeSet<String> = resources
            .iter()
            .filter(|r| r.get("resource_type") == Some(&json!("github_repo")))
            .filter_map(|r| {
                let url = r
                    .get("resource_ref")
                    .and_then(Value::as_object)
                    .and_then(|reference| reference.get("url"))
                    .unwrap_or(&Value::Null);
                repo_name(url)
            })
            .collect();
        let repos: Vec<String> = repos.into_iter().collect();
        let entry = json!({ "at": self.now_iso(), "repos": repos });
        self.repos_cache().insert(project_id.to_owned(), entry);
        Ok(Some(repos))
    }

    fn dependency_repos(
        &mut self,
        owners: &BTreeSet<String>,
    ) -> Result<Option<BTreeSet<String>>, Fail> {
        let mut found = BTreeSet::new();
        for owner in owners {
            for author in self.cfg.authors.clone() {
                let prs = match self.env.search_prs(owner, &author) {
                    Ok(value) => value,
                    Err(Fail::Runtime(_)) => return Ok(None),
                    Err(other) => return Err(other),
                };
                for pr in prs.as_array().into_iter().flatten() {
                    let name = str_or_empty(
                        pr.get("repository")
                            .and_then(Value::as_object)
                            .and_then(|repository| repository.get("nameWithOwner")),
                    )
                    .to_lowercase();
                    if !name.is_empty() {
                        found.insert(name);
                    }
                }
            }
        }
        Ok(Some(found))
    }

    /// Flip one trigger and return its enabled state read back (`None`: gone).
    fn set_enabled(
        &mut self,
        autopilot: &str,
        trigger: &Obj,
        enabled: bool,
    ) -> Result<Option<bool>, Fail> {
        let trigger_id = py_str(&trigger["id"]);
        self.env
            .trigger_update(autopilot, &trigger_id, enabled, None)?;
        self.changes += 1.0;
        let after = self
            .env
            .trigger_list(autopilot)?
            .into_iter()
            .find(|t| py_str(&t["id"]) == trigger_id);
        let Some(after) = after else {
            return Ok(None);
        };
        let schedule = |t: &Obj| {
            (
                t.get("cron_expression").cloned(),
                t.get("timezone").cloned(),
            )
        };
        if schedule(&after) != schedule(trigger) {
            let expression = py_str(trigger.get("cron_expression").unwrap_or(&Value::Null));
            let timezone = py_str(trigger.get("timezone").unwrap_or(&Value::Null));
            self.env.trigger_update(
                autopilot,
                &trigger_id,
                enabled,
                Some((&expression, &timezone)),
            )?;
        }
        Ok(Some(after.get("enabled").is_some_and(truthy)))
    }

    fn budget_spent(&self) -> bool {
        self.changes >= self.cfg.max_changes
    }

    fn close(&mut self, autopilot_id: &str, autopilot: &Obj, apply: bool) -> Result<Obj, Fail> {
        let targets: Vec<Obj> = self
            .env
            .trigger_list(autopilot_id)?
            .into_iter()
            .filter(|t| {
                t.get("kind") == Some(&json!("schedule")) && t.get("enabled").is_some_and(truthy)
            })
            .collect();
        if targets.is_empty() {
            return Ok(obj(
                json!({"action": "none", "reason": "no_enabled_schedule_trigger"}),
            ));
        }
        if !apply {
            let ids: Vec<Value> = targets.iter().map(|t| t["id"].clone()).collect();
            return Ok(obj(json!({"action": "would_close", "triggers": ids})));
        }
        let mut held: Vec<Value> = Vec::new();
        let entry = |held: &[Value], gate: &Self| {
            json!({
                "project_id": autopilot.get("project_id").cloned().unwrap_or(Value::Null),
                "title": autopilot.get("title").cloned().unwrap_or(Value::Null),
                "since": gate.now_iso(),
                "triggers": held,
            })
        };
        for trigger in &targets {
            if self.budget_spent() {
                break;
            }
            // Record before writing: a trigger this gate turned off must never be forgotten.
            let mut kept = Obj::new();
            for key in ["id", "cron_expression", "timezone", "label"] {
                kept.insert(
                    key.to_owned(),
                    trigger.get(key).cloned().unwrap_or(Value::Null),
                );
            }
            held.push(Value::Object(kept));
            let recorded = entry(&held, self);
            self.gated().insert(autopilot_id.to_owned(), recorded);
            let after = self.set_enabled(autopilot_id, trigger, false)?;
            if after != Some(false) {
                held.pop(); // still enabled or gone: nothing to give back later
                let recorded = entry(&held, self);
                self.gated().insert(autopilot_id.to_owned(), recorded);
            }
        }
        if held.is_empty() {
            self.gated().remove(autopilot_id);
        }
        let ids: Vec<Value> = held.iter().map(|t| t["id"].clone()).collect();
        Ok(obj(
            json!({"action": "closed", "triggers": ids, "requested": targets.len()}),
        ))
    }

    fn release(&mut self, autopilot_id: &str, apply: bool, reason: &str) -> Result<Obj, Fail> {
        let entry = self
            .gated()
            .get(autopilot_id)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let holding: Vec<Obj> = entry
            .get("triggers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .filter(|t| t.get("id").is_some_and(truthy))
            .cloned()
            .collect();
        if !apply {
            let ids: Vec<Value> = holding.iter().map(|t| t["id"].clone()).collect();
            return Ok(obj(
                json!({"action": "would_release", "reason": reason, "triggers": ids}),
            ));
        }
        let current: Vec<Obj> = self.env.trigger_list(autopilot_id)?;
        let mut left: Vec<Obj> = Vec::new();
        for trigger in &holding {
            let Some(live) = current
                .iter()
                .rev()
                .find(|t| t.get("id") == trigger.get("id"))
            else {
                continue; // deleted by someone else: nothing to restore
            };
            if live.get("enabled").is_some_and(truthy) {
                continue; // someone already enabled it
            }
            if self.budget_spent() {
                left.push(trigger.clone());
                continue;
            }
            let mut merged = live.clone();
            merged.extend(trigger.clone());
            match self.set_enabled(autopilot_id, &merged, true) {
                Ok(after) => {
                    if after == Some(false) {
                        left.push(trigger.clone());
                    }
                }
                Err(Fail::Runtime(_)) => left.push(trigger.clone()),
                Err(other) => return Err(other),
            }
        }
        if left.is_empty() {
            self.gated().remove(autopilot_id);
        } else if let Some(Value::Object(stored)) = self.gated().get_mut(autopilot_id) {
            stored.insert(
                "triggers".to_owned(),
                Value::Array(left.iter().cloned().map(Value::Object).collect()),
            );
        }
        let released: Vec<Value> = holding
            .iter()
            .filter(|t| !left.contains(t))
            .map(|t| t["id"].clone())
            .collect();
        let action = if left.is_empty() {
            "released"
        } else {
            "partially_released"
        };
        Ok(obj(
            json!({"action": action, "reason": reason, "triggers": released}),
        ))
    }

    /// `safe`: capture a runtime failure as an `error` action and keep going.
    fn safe(&mut self, result: &mut Obj, outcome: Result<Obj, Fail>) -> Result<Obj, OpsError> {
        match outcome {
            Ok(done) => Ok(done),
            Err(Fail::Runtime(message)) => {
                let message = cut200(&message);
                if let Some(Value::Array(errors)) = result.get_mut("errors") {
                    errors.push(Value::String(message.clone()));
                }
                Ok(obj(json!({"action": "error", "error": message})))
            }
            Err(Fail::Invalid(err)) => Err(err),
        }
    }

    fn run(&mut self, apply: bool) -> Result<Obj, OpsError> {
        let mut result = obj(json!({
            "ok": true, "apply": apply, "opened": [], "closed": [], "held": 0, "errors": [],
        }));
        let gated_ids: Vec<String> = self.gated().keys().cloned().collect();
        if !self.cfg.enabled {
            for id in &gated_ids {
                let outcome = self.release(id, apply, "gate_disabled");
                let mut entry = obj(json!({ "autopilot": id }));
                entry.extend(self.safe(&mut result, outcome)?);
                push(&mut result, "opened", Value::Object(entry));
            }
            let held = self.gated().len();
            result.insert("held".to_owned(), json!(held));
            return Ok(result);
        }
        let intakes = match self.intakes() {
            Ok(intakes) => intakes,
            Err(Fail::Runtime(message)) => {
                // Without the Autopilot list nothing can be decided.
                result.insert("ok".to_owned(), json!(false));
                result.insert(
                    "error".to_owned(),
                    json!(format!("autopilot_list_failed: {}", cut200(&message))),
                );
                return Ok(result);
            }
            Err(Fail::Invalid(err)) => return Err(err),
        };
        // A dict keyed by id: later duplicates replace the value, the first position stays.
        let mut active: Vec<(String, Obj)> = Vec::new();
        for autopilot in intakes {
            if autopilot.get("status") != Some(&json!("active")) {
                continue;
            }
            let Some(Value::String(id)) = autopilot.get("id") else {
                return Err(bad("an active intake needs a string id"));
            };
            match active.iter_mut().find(|(known, _)| known == id) {
                Some(slot) => slot.1 = autopilot,
                None => active.push((id.clone(), autopilot)),
            }
        }
        let backlog = self.backlog_projects().map_err(into_ops)?;
        let mut repos: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
        for (_, autopilot) in &active {
            let raw = &autopilot["project_id"];
            let names = self.project_repos(&py_str(raw)).map_err(into_ops)?;
            repos.insert(raw.to_string(), names);
        }
        let owners: BTreeSet<String> = repos
            .values()
            .flatten()
            .flatten()
            .map(|name| name.split('/').next().unwrap_or_default().to_owned())
            .collect();
        let deps = if owners.is_empty() {
            Some(BTreeSet::new())
        } else {
            self.dependency_repos(&owners).map_err(into_ops)?
        };
        result.insert(
            "reads".to_owned(),
            json!({
                "intakes": active.len(),
                "backlog_projects": backlog.as_ref().map(BTreeSet::len),
                "dependency_repos": deps.as_ref().map(BTreeSet::len),
            }),
        );

        // Gated Autopilots that are no longer active intakes get their triggers back.
        for id in &gated_ids {
            if active.iter().any(|(known, _)| known == id) {
                continue;
            }
            let title = self
                .gated()
                .get(id)
                .and_then(|entry| entry.get("title"))
                .cloned()
                .unwrap_or(Value::Null);
            let outcome = self.release(id, apply, "not_an_active_intake");
            let mut entry = obj(json!({ "autopilot": id, "title": title }));
            entry.extend(self.safe(&mut result, outcome)?);
            push(&mut result, "opened", Value::Object(entry));
        }
        let mut ordered: Vec<&(String, Obj)> = active.iter().collect();
        ordered.sort_by_key(|(_, a)| py_str(a.get("title").unwrap_or(&Value::Null)));
        for (id, autopilot) in ordered {
            let title = py_str(autopilot.get("title").unwrap_or(&Value::Null));
            let key: String = title
                .chars()
                .skip(self.cfg.prefix.chars().count())
                .collect();
            let raw = &autopilot["project_id"];
            let project = py_str(raw);
            let names = repos
                .get(&Value::String(project.clone()).to_string())
                .and_then(|names| names.as_deref());
            let reason = why_open(
                backlog.as_ref(),
                &project,
                &key,
                &self.maintenance,
                names,
                deps.as_ref(),
            );
            let is_gated = self.gated().contains_key(id);
            if let (Some(reason), true) = (reason, is_gated) {
                let outcome = self.release(id, apply, reason);
                let mut entry = obj(json!({
                    "autopilot": id,
                    "title": autopilot.get("title").cloned().unwrap_or(Value::Null),
                }));
                entry.extend(self.safe(&mut result, outcome)?);
                push(&mut result, "opened", Value::Object(entry));
            } else if reason.is_none() && !is_gated {
                let outcome = self.close(id, autopilot, apply);
                let out = self.safe(&mut result, outcome)?;
                if out.get("action") != Some(&json!("none")) {
                    let mut entry = obj(json!({
                        "autopilot": id,
                        "title": autopilot.get("title").cloned().unwrap_or(Value::Null),
                    }));
                    entry.extend(out);
                    push(&mut result, "closed", Value::Object(entry));
                }
            }
        }
        let held = self.gated().len();
        result.insert("held".to_owned(), json!(held));
        let ok = result["errors"].as_array().is_some_and(Vec::is_empty);
        result.insert("ok".to_owned(), json!(ok));
        Ok(result)
    }
}

fn into_ops(fail: Fail) -> OpsError {
    match fail {
        Fail::Invalid(err) => err,
        Fail::Runtime(message) => OpsError::failed(message),
    }
}

fn obj(value: Value) -> Obj {
    match value {
        Value::Object(map) => map,
        _ => Obj::new(),
    }
}

fn push(result: &mut Obj, key: &str, value: Value) {
    if let Some(Value::Array(list)) = result.get_mut(key) {
        list.push(value);
    }
}

// ---- ops ------------------------------------------------------------------------

fn make_gate(request: &Obj) -> Result<Gate, OpsError> {
    let cfg = Cfg::parse(&get_obj(request, "cfg")?)?;
    let mut state = get_obj(request, "state")?;
    for key in ["gated", "repos"] {
        match state.get(key) {
            None => {
                state.insert(key.to_owned(), json!({}));
            }
            Some(Value::Object(_)) => {}
            Some(_) => return Err(bad(format!("state.{key} must be an object"))),
        }
    }
    let now = match request.get("now") {
        Some(Value::String(text)) => {
            parse_iso(text).ok_or_else(|| bad("now must be a timezone-aware ISO 8601 timestamp"))?
        }
        _ => return Err(bad("now must be a string")),
    };
    Ok(Gate {
        env: Env::from_request(request)?,
        cfg,
        state,
        now,
        maintenance: get_obj(request, "maintenance")?,
        changes: 0.0,
    })
}

fn string_list(request: &Obj, key: &str) -> Result<Vec<String>, OpsError> {
    match request.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => Ok(s.clone()),
                _ => Err(bad(format!("{key} must hold strings"))),
            })
            .collect(),
        _ => Err(bad(format!("{key} must be an array"))),
    }
}

fn optional_list(request: &Obj, key: &str) -> Result<Option<Vec<String>>, OpsError> {
    match request.get(key) {
        Some(Value::Null) => Ok(None),
        Some(_) => string_list(request, key).map(Some),
        None => Err(bad(format!("missing {key}"))),
    }
}

fn calls_of(gate: &Gate) -> Value {
    Value::Array(gate.env.calls.clone())
}

fn sorted(set: &BTreeSet<String>) -> Value {
    json!(set.iter().collect::<Vec<_>>())
}

/// Dispatch one stdio request on its `op`.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let Value::Object(request) = request else {
        return Err(bad("request must be an object"));
    };
    let Some(op) = request.get("op").and_then(Value::as_str) else {
        return Err(bad("op must be a string"));
    };
    match op {
        "repo_name" => {
            let url = request.get("url").ok_or_else(|| bad("missing url"))?;
            Ok(repo_name(url).map_or(Value::Null, Value::String))
        }
        "rows" => {
            let value = request.get("value").ok_or_else(|| bad("missing value"))?;
            let Some(Value::String(key)) = request.get("key") else {
                return Err(bad("key must be a string"));
            };
            Ok(Value::Array(
                rows(value, key).into_iter().map(Value::Object).collect(),
            ))
        }
        "why_open" => {
            let Some(Value::String(project)) = request.get("project_id") else {
                return Err(bad("project_id must be a string"));
            };
            let key = match request.get("key") {
                None => String::new(),
                Some(Value::String(key)) => key.clone(),
                Some(_) => return Err(bad("key must be a string")),
            };
            let backlog = optional_list(&request, "backlog")?.map(|l| l.into_iter().collect());
            let repos = optional_list(&request, "repos")?;
            let deps =
                optional_list(&request, "dependency_repos")?.map(|l| l.into_iter().collect());
            let reason = why_open(
                backlog.as_ref(),
                project,
                &key,
                &get_obj(&request, "maintenance")?,
                repos.as_deref(),
                deps.as_ref(),
            );
            Ok(reason.map_or(Value::Null, |r| Value::String(r.to_owned())))
        }
        "filter_intakes" | "backlog_projects" | "project_repos" | "dependency_repos" | "run" => {
            let mut gate = make_gate(&request)?;
            let outcome = scripted(&mut gate, op, &request);
            outcome.map_err(into_ops)
        }
        _ => Err(bad(format!("unknown op: {op}"))),
    }
}

fn scripted(gate: &mut Gate, op: &str, request: &Obj) -> Result<Value, Fail> {
    match op {
        "filter_intakes" => Ok(Value::Array(
            gate.intakes()?.into_iter().map(Value::Object).collect(),
        )),
        "backlog_projects" => {
            let projects = gate.backlog_projects()?;
            Ok(json!({
                "projects": projects.as_ref().map_or(Value::Null, sorted),
                "calls": calls_of(gate),
            }))
        }
        "project_repos" => {
            let Some(Value::String(project)) = request.get("project_id") else {
                return Err(invalid("project_id must be a string"));
            };
            let repos = gate.project_repos(project)?;
            Ok(json!({
                "repos": repos,
                "state": gate.state,
                "calls": calls_of(gate),
            }))
        }
        "dependency_repos" => {
            let owners: BTreeSet<String> = string_list(request, "owners")?.into_iter().collect();
            let repos = gate.dependency_repos(&owners)?;
            Ok(json!({
                "repos": repos.as_ref().map_or(Value::Null, sorted),
                "calls": calls_of(gate),
            }))
        }
        _ => {
            let Some(Value::Bool(apply)) = request.get("apply") else {
                return Err(invalid("apply must be a boolean"));
            };
            let result = gate.run(*apply)?;
            let triggers: Obj = gate
                .env
                .live
                .iter()
                .map(|(id, list)| {
                    (
                        id.clone(),
                        Value::Array(list.iter().cloned().map(Value::Object).collect()),
                    )
                })
                .collect();
            Ok(json!({
                "result": result,
                "state": gate.state,
                "triggers": triggers,
                "calls": calls_of(gate),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_names_follow_the_python_pattern() {
        let name = |url: &str| repo_name(&json!(url));
        assert_eq!(
            name("https://github.com/eiei114/Pi-Lingua").as_deref(),
            Some("eiei114/pi-lingua")
        );
        assert_eq!(
            name("git@github.com:Owner/Repo.GIT/").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(name("https://example.com/x"), None);
        assert_eq!(name("https://github.com/owner/repo#readme"), None);
        assert_eq!(name("https://github.com/owner"), None);
    }

    #[test]
    fn timestamps_round_trip() {
        let stamp = parse_iso("2026-12-05T10:00:00+09:00").unwrap();
        assert_eq!(format_iso(stamp), "2026-12-05T10:00:00+09:00");
        let zulu = parse_iso("2026-12-05T10:00:00.5Z").unwrap();
        assert_eq!(format_iso(zulu), "2026-12-05T10:00:00.500000+00:00");
        assert!(parse_iso("2026-12-05T10:00:00").is_none());
    }
}
