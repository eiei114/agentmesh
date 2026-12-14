//! Read-only projection of the fixed-model free implementation lane inventory.
//!
//! This ports `dispatch_inventory` and `active_lanes` from the vault's
//! `free_implementation_lanes.py`. Every upstream input the Python functions
//! would have loaded is handed in by the caller instead:
//!
//! - `policy`: the parsed `Registry/free-implementation-lanes.json`.
//! - `inventory`: the parsed state-directory `implementation-lanes.json`.
//! - `exhausted_models`: the already-computed exhausted model set, as an object
//!   keyed by model ID (the shape of the controller's `exhausted_models` state)
//!   or as an array of model IDs. Object values are ignored, exactly as
//!   Python's membership test ignores them.
//!
//! Python computes that set from `health.json` under a 24-hour TTL. The port
//! never reads `health.json`, never samples the clock and never writes state;
//! it loads no registry, Multica CLI result, network or git data. Python stays
//! authoritative.
//!
//! `null` marks an upstream value as unavailable: unreadable or invalid policy
//! or inventory, or an unreadable exhaustion state. Python's `dispatch_inventory`
//! catches exactly that case and returns `(None, [])`, disabling only the free
//! fleet, so the projection reports `available: false` with no policy, no lanes
//! and no names.
//!
//! Two behaviours look like bugs and are the Python contract:
//!
//! - `active_lane_names` lists every active lane, an exhausted one included.
//!   The `exhausted` flag on each projected lane is what distinguishes them, so
//!   rank order and the name list stay identical to Python's.
//! - Only `active` rows are projected and only they carry a rank, but a
//!   duplicate active rank rejects the whole projection instead of picking one
//!   of the tied rows.

use std::collections::HashSet;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Value};

/// Highest accepted `top_n` in the policy.
pub const TOP_N_CEILING: u64 = 32;
/// Highest accepted `per_lane_cap` in the policy.
pub const PER_LANE_CAP_CEILING: u64 = 2;
/// Highest accepted `global_free_cap` in the policy.
pub const GLOBAL_FREE_CAP_CEILING: u64 = 32;

const LANE_STATES: [&str; 3] = ["active", "draining", "archived"];

/// Result of one projection: the loaded policy, the active lanes and their names.
#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    policy: Option<Map<String, Value>>,
    lanes: Vec<Value>,
    names: Vec<String>,
}

impl Projection {
    /// True when every upstream input was readable and validated.
    #[must_use]
    pub fn available(&self) -> bool {
        self.policy.is_some()
    }

    /// The projected active lanes, in rank order, each with its exhaustion flag.
    #[must_use]
    pub fn lanes(&self) -> &[Value] {
        &self.lanes
    }

    /// Every active lane name, in the same rank order as [`Self::lanes`].
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The stdout document for this projection.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "available": self.available(),
            "policy": match &self.policy {
                Some(policy) => Value::Object(policy.clone()),
                None => Value::Null,
            },
            "lanes": self.lanes.clone(),
            "active_lane_names": self.names.clone(),
        })
    }

    fn unavailable() -> Self {
        Self {
            policy: None,
            lanes: Vec::new(),
            names: Vec::new(),
        }
    }
}

/// Python truthiness for the six JSON value kinds.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(rows) => !rows.is_empty(),
    }
}

/// Python `value == 1`, which also accepts `true` and `1.0`.
fn equals_one(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() == Some(1.0),
        _ => false,
    }
}

/// A JSON number Python's `type(value) is int` accepts, as a count.
///
/// `as_u64` is `None` for `1.0`, `true`, a negative number and a non-number.
fn exact_count(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// `re.fullmatch(r"[A-Za-z0-9 -]+ ", name_prefix)`: at least one name
/// character and then a trailing space.
fn valid_name_prefix(prefix: &str) -> bool {
    prefix.len() >= 2
        && prefix.ends_with(' ')
        && prefix
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == ' ' || ch == '-')
}

/// `lane_name(model, policy)`; `None` where Python raises `ValueError`.
fn lane_name(model: &Value, name_prefix: &str) -> Option<String> {
    let text = model.as_str()?;
    let rest = text.strip_prefix("opencode/")?;
    // `removesuffix` drops only an exact suffix, so a model without `-free`
    // keeps the whole remainder.
    let short = rest.strip_suffix("-free").unwrap_or(rest);
    if short.is_empty()
        || !short
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
    {
        return None;
    }
    Some(format!("{name_prefix}{short}"))
}

/// Python set-membership key for a JSON value, or `None` when it is unhashable.
///
/// Python hashes `1`, `1.0` and `true` alike. Only a row that fails validation
/// straight afterwards reaches that tie, and that row disables the fleet either
/// way, so treating them as equal keeps the duplicate check faithful without
/// changing any accepted input.
fn set_key(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("none".to_owned()),
        Value::Bool(flag) => Some(format!(
            "number:{:016x}",
            f64::from(u8::from(*flag)).to_bits()
        )),
        Value::String(text) => Some(format!("string:{text}")),
        Value::Number(number) => number
            .as_f64()
            .map(|float| format!("number:{:016x}", float.to_bits())),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn validate_policy(value: &Value) -> Option<Map<String, Value>> {
    let policy = value.as_object()?;
    if !policy.get("schema_version").is_some_and(equals_one)
        || !policy.get("template_id").is_some_and(truthy)
    {
        return None;
    }
    let prefix = policy.get("name_prefix").and_then(Value::as_str)?;
    if !valid_name_prefix(prefix) {
        return None;
    }
    for (key, ceiling) in [
        ("top_n", TOP_N_CEILING),
        ("per_lane_cap", PER_LANE_CAP_CEILING),
        ("global_free_cap", GLOBAL_FREE_CAP_CEILING),
    ] {
        let count = policy.get(key).and_then(exact_count)?;
        if count < 1 || count > ceiling {
            return None;
        }
    }
    Some(policy.clone())
}

/// One validated inventory row.
struct Lane {
    row: Value,
    model: String,
    name: String,
    rank: Option<u64>,
}

fn validate_inventory(value: &Value, policy: &Map<String, Value>) -> Option<Vec<Lane>> {
    let inventory = value.as_object()?;
    if !inventory.get("schema_version").is_some_and(equals_one) {
        return None;
    }
    let rows = inventory.get("lanes")?.as_array()?;
    // A lane ID is a string, so a non-string template ID can never collide with
    // one; Python compares the raw values and likewise never matches.
    let template_id = policy.get("template_id").and_then(Value::as_str);
    let prefix = policy.get("name_prefix")?.as_str()?;

    let mut ids: HashSet<String> = HashSet::new();
    let mut models: HashSet<String> = HashSet::new();
    let mut names: HashSet<String> = HashSet::new();
    let mut ranks: HashSet<u64> = HashSet::new();
    let mut lanes = Vec::with_capacity(rows.len());

    for row in rows {
        let object = row.as_object()?;
        let id = object.get("id").and_then(Value::as_str)?;
        if id.is_empty() || template_id == Some(id) {
            return None;
        }
        let model = object.get("model")?;
        let name = object.get("name")?;
        let derived = lane_name(model, prefix)?;
        if name.as_str() != Some(derived.as_str()) {
            return None;
        }
        let state = object.get("state")?.as_str()?;
        if !LANE_STATES.contains(&state) {
            return None;
        }
        let rank = if state == "active" {
            let rank = object.get("rank").and_then(exact_count)?;
            if rank < 1 {
                return None;
            }
            Some(rank)
        } else {
            None
        };

        // Python adds each identity to its sets after the per-row checks, and
        // rejects the first duplicate of an ID, model or name, or of an active
        // rank. `set_key` cannot fail for a row that reached this point.
        if !ids.insert(id.to_owned()) {
            return None;
        }
        if let Some(key) = set_key(model) {
            if !models.insert(key) {
                return None;
            }
        }
        if let Some(key) = set_key(name) {
            if !names.insert(key) {
                return None;
            }
        }
        if let Some(rank) = rank {
            if !ranks.insert(rank) {
                return None;
            }
        }
        lanes.push(Lane {
            row: row.clone(),
            model: model.as_str().unwrap_or_default().to_owned(),
            name: derived,
            rank,
        });
    }
    Some(lanes)
}

/// Exhausted model IDs.
///
/// Python's `active_exhausted` keeps them as a dict keyed by model and dispatch
/// tests membership against it. A plain array of IDs answers that same
/// membership question, so both shapes are accepted; any other shape leaves
/// the set unknown, which disables the fleet the way Python's `TypeError` does.
fn exhausted_models(value: &Value) -> Option<HashSet<String>> {
    match value {
        Value::Object(rows) => Some(rows.keys().cloned().collect()),
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
        ),
        _ => None,
    }
}

/// Project the active lanes from already-loaded upstream inputs.
///
/// A `None` input, or one Python's loader would reject, yields an unavailable
/// projection. `exhausted` is the object keyed by model ID or an array of IDs.
#[must_use]
pub fn project(
    policy: Option<&Value>,
    inventory: Option<&Value>,
    exhausted: Option<&Value>,
) -> Projection {
    let Some(policy) = policy.and_then(validate_policy) else {
        return Projection::unavailable();
    };
    let Some(exhausted) = exhausted.and_then(exhausted_models) else {
        return Projection::unavailable();
    };
    let Some(lanes) = inventory.and_then(|input| validate_inventory(input, &policy)) else {
        return Projection::unavailable();
    };

    let mut active: Vec<&Lane> = lanes.iter().filter(|lane| lane.rank.is_some()).collect();
    // Validation rejected duplicate ranks, so the order is total.
    active.sort_by_key(|lane| lane.rank.unwrap_or_default());

    let projected = active
        .iter()
        .map(|lane| {
            let mut row = lane.row.as_object().cloned().unwrap_or_default();
            row.insert(
                "exhausted".to_owned(),
                Value::Bool(exhausted.contains(&lane.model)),
            );
            Value::Object(row)
        })
        .collect();
    let names = active.iter().map(|lane| lane.name.clone()).collect();
    Projection {
        policy: Some(policy),
        lanes: projected,
        names,
    }
}

/// Dispatch one stdio request without consulting any external state.
///
/// The request must be an object with `policy`, `inventory` and
/// `exhausted_models`. `null` marks that upstream value as unavailable; a
/// missing key is a caller bug, because the Python wrapper knows which upstream
/// read failed and can only pass `null` for it.
pub fn handle(value: Value) -> Result<Value, OpsError> {
    let request = value
        .as_object()
        .ok_or_else(|| OpsError::invalid_request("request must be an object"))?;
    let mut inputs: [Option<&Value>; 3] = [None; 3];
    for (slot, key) in inputs
        .iter_mut()
        .zip(["policy", "inventory", "exhausted_models"])
    {
        let value = request
            .get(key)
            .ok_or_else(|| OpsError::invalid_request(format!("request is missing {key}")))?;
        *slot = (!value.is_null()).then_some(value);
    }
    Ok(project(inputs[0], inputs[1], inputs[2]).to_json())
}
