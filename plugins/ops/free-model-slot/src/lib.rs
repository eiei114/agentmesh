//! Read-only ranking and assignment planning for a caller-supplied free-model snapshot.

use std::cmp::Ordering;

use agentmesh_ops_kit::OpsError;
use serde_json::{json, Map, Number, Value};
use time::Duration;

const EXTERNAL_V1: &str = "external-benchmarks-v1";
const EXTERNAL_V2: &str = "external-benchmarks-v2";
const EXTERNAL_GATES: [&str; 5] = [
    "free",
    "available",
    "not_deprecated",
    "tool_metadata",
    "not_exhausted",
];
const LEGACY_GATES: [&str; 5] = ["free", "available", "not_deprecated", "smoke", "tools"];
/// The Pi runtime every free lane uses unless its agent is pinned elsewhere.
pub const FREE_RUNTIME: &str = "88eb84fe-5f4f-458c-ae60-db4d82af877a";
/// The Mac mini iOS runtime, which an `mac-mini-ios` agent never leaves.
pub const MAC_IOS_FREE_RUNTIME: &str = "98c9b053-6be0-4fe5-823d-0d5e05b268fc";
/// Spread the slot over this many passing models so one model's free cap stops
/// few agents. Same value as the module's `SPREAD`.
pub const SPREAD: usize = 8;
/// The module's `EXHAUSTION_TTL`: one model's usage cap lasts a day.
pub const EXHAUSTION_TTL_SECONDS: i64 = 24 * 60 * 60;

/// The controller's timestamp wire format.
///
/// `lane_health.parse` accepts the whole of Python's `datetime.fromisoformat`,
/// and the exhaustion filter feeds its answer straight into an aware `now`
/// subtraction. This adapter answers only the offset-bearing RFC 3339 spelling
/// the controller writes with `datetime.isoformat`, so a naive value is
/// unreadable here; `testdata/README.md` records that boundary.
mod timestamp {
    use time::format_description::well_known::Rfc3339;
    use time::OffsetDateTime;

    /// Parse an offset-bearing RFC 3339 stamp, truncated to Python's microseconds.
    pub(super) fn parse(raw: &str) -> Option<OffsetDateTime> {
        let stamp = OffsetDateTime::parse(raw, &Rfc3339).ok()?;
        stamp.replace_nanosecond(stamp.microsecond() * 1_000).ok()
    }
}

/// Both base prices and every additional cost must be numeric zero, not false.
pub fn zero_cost(meta: &Value) -> bool {
    meta["cost"].as_object().is_some_and(|cost| {
        cost.contains_key("input")
            && cost.contains_key("output")
            && cost.values().all(|value| value.as_f64() == Some(0.0))
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// External snapshots require exactly the external gates; legacy snapshots
/// require exactly the legacy gates and at least two successful evaluations.
pub fn passing(row: &Value) -> bool {
    let external = matches!(
        row["ranking_method"].as_str(),
        Some(EXTERNAL_V1 | EXTERNAL_V2)
    );
    let required = if external {
        EXTERNAL_GATES
    } else {
        LEGACY_GATES
    };
    let gates_match = row["gates"].as_object().is_some_and(|gates| {
        gates.len() == required.len()
            && required.iter().all(|gate| {
                gates.get(*gate).is_some_and(|value| {
                    // Python dictionary equality treats numeric 1 as equal to True.
                    value.as_bool() == Some(true) || value.as_f64() == Some(1.0)
                })
            })
    });
    gates_match
        && (external
            || row["evals"].as_array().is_some_and(|evals| {
                evals.len() >= 2 && evals.iter().all(|eval| truthy(&eval["passed"]))
            }))
}

#[derive(Clone, Copy)]
enum Numeric {
    Integer(i128),
    Float(f64),
}

impl Numeric {
    fn negative(value: &Value, field: &str) -> Result<Self, OpsError> {
        if let Some(value) = value.as_i64() {
            Ok(Self::Integer(-i128::from(value)))
        } else if let Some(value) = value.as_u64() {
            Ok(Self::Integer(-i128::from(value)))
        } else if let Some(value) = value.as_f64() {
            Ok(Self::Float(-value))
        } else if let Some(value) = value.as_bool() {
            Ok(Self::Integer(-i128::from(value)))
        } else {
            Err(OpsError::invalid_request(format!(
                "{field} must be numeric"
            )))
        }
    }

    fn cmp(self, other: Self) -> Ordering {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a.cmp(&b),
            (Self::Float(a), Self::Float(b)) => compare_finite(a, b),
            (Self::Integer(a), Self::Float(b)) => compare_integer_float(a, b),
            (Self::Float(a), Self::Integer(b)) => compare_integer_float(b, a).reverse(),
        }
    }

    fn json(self) -> Value {
        match self {
            Self::Integer(value) => {
                Number::from_i128(value).map_or_else(|| json!(value as f64), Value::Number)
            }
            Self::Float(value) => json!(value),
        }
    }
}

fn compare_finite(a: f64, b: f64) -> Ordering {
    // Unlike total_cmp, Python treats -0.0 and 0.0 as equal. JSON numbers are finite.
    a.partial_cmp(&b).expect("finite JSON numbers")
}

fn compare_integer_float(integer: i128, float: f64) -> Ordering {
    // Compare the integer part without rounding the integer to f64. The
    // saturating cast is safe for ordering: our integers are at most u64 wide.
    integer
        .cmp(&(float as i128))
        .then_with(|| compare_finite(0.0, float.fract()))
}

/// The sortable Python tuple: three negated metrics followed by model ID.
pub struct RankingKey<'a> {
    metrics: [Numeric; 3],
    model: &'a str,
}

impl RankingKey<'_> {
    pub fn compare(&self, other: &Self) -> Ordering {
        self.metrics[0]
            .cmp(other.metrics[0])
            .then_with(|| self.metrics[1].cmp(other.metrics[1]))
            .then_with(|| self.metrics[2].cmp(other.metrics[2]))
            .then_with(|| self.model.cmp(other.model))
    }

    fn json(&self) -> Value {
        let [first, second, third] = self.metrics.map(Numeric::json);
        json!([first, second, third, self.model])
    }
}

fn object_field<'a>(value: &'a Value, field: &str) -> Result<Option<&'a Value>, OpsError> {
    match value.get(field) {
        Some(value) if !value.is_object() => Err(OpsError::invalid_request(format!(
            "{field} must be an object"
        ))),
        value => Ok(value),
    }
}

fn metric(object: Option<&Value>, field: &str, default: Numeric) -> Result<Numeric, OpsError> {
    object
        .and_then(|object| object.get(field))
        .map_or(Ok(default), |value| Numeric::negative(value, field))
}

/// V2 uses quality, completions and uncapped context. Older methods use score.
pub fn ranking_key(row: &Value) -> Result<RankingKey<'_>, OpsError> {
    let model = row["model"]
        .as_str()
        .ok_or_else(|| OpsError::invalid_request("model must be a string"))?;
    let zero = Numeric::Integer(0);
    let metrics = if row["ranking_method"] == EXTERNAL_V2 {
        let limit = object_field(row, "metadata")?
            .map(|metadata| object_field(metadata, "limit"))
            .transpose()?
            .flatten();
        [
            metric(
                object_field(row, "benchmark")?,
                "quality",
                Numeric::Float(-0.25),
            )?,
            metric(object_field(row, "real_runs")?, "completed", zero)?,
            metric(limit, "context", zero)?,
        ]
    } else {
        [Numeric::negative(&row["score"], "score")?, zero, zero]
    };
    Ok(RankingKey { metrics, model })
}

/// Return the original passing rows in stable key order. Failing rows need no key.
pub fn winners(rows: &[Value]) -> Result<Vec<&Value>, OpsError> {
    let mut ranked = Vec::new();
    for row in rows {
        if !row.is_object() {
            return Err(OpsError::invalid_request("models must contain objects"));
        }
        if passing(row) {
            ranked.push((ranking_key(row)?, row));
        }
    }
    ranked.sort_by(|(a, _), (b, _)| a.compare(b));
    Ok(ranked.into_iter().map(|(_, row)| row).collect())
}

/// The runtime a free target uses: the Mac mini iOS runtime for an
/// `mac-mini-ios` agent, the shared Pi runtime otherwise.
pub fn free_runtime_id(agent: Option<&Value>) -> &'static str {
    let constrained = agent
        .and_then(|agent| agent.get("runtime_constraint"))
        .and_then(Value::as_str)
        == Some("mac-mini-ios");
    if constrained {
        MAC_IOS_FREE_RUNTIME
    } else {
        FREE_RUNTIME
    }
}

/// A free lane profile: the agent's runtime, the model, no thinking level and
/// no extra arguments.
pub fn free_profile(model: &str, agent: Option<&Value>) -> Value {
    json!({
        "runtime_id": free_runtime_id(agent),
        "model": model,
        "thinking_level": "",
        "custom_args": [],
    })
}

fn required<'a>(agent: &'a Value, field: &str) -> Result<&'a Value, OpsError> {
    agent
        .get(field)
        .ok_or_else(|| OpsError::invalid_request(format!("agent {field} is required")))
}

/// An absent or null `agent` means the shared runtime, like Python's `agent or {}`.
fn optional_agent(request: &Value) -> Result<Option<&Value>, OpsError> {
    match request.get("agent") {
        None | Some(Value::Null) => Ok(None),
        Some(value) if value.is_object() => Ok(Some(value)),
        Some(_) => Err(OpsError::invalid_request("agent must be an object")),
    }
}

/// Round-robin over the top [`SPREAD`] passing models, core agents first so
/// they take rank 1, 2, ...; `luna_pinned` agents keep their exact fallback and
/// are skipped, and an agent the round-robin did not reach keeps its fallback
/// too. This is a plan: nothing is applied and no model data is fetched.
pub fn assignment(slot: &Value, ranking: &Value, exclude: &[Value]) -> Result<Value, OpsError> {
    let rows = ranking["models"]
        .as_array()
        .ok_or_else(|| OpsError::invalid_request("ranking models must be an array"))?;
    let top: Vec<&Value> = winners(rows)?
        .into_iter()
        .filter(|row| !exclude.contains(&row["model"]))
        .take(SPREAD)
        .collect();
    let agents = slot["agents"]
        .as_array()
        .ok_or_else(|| OpsError::invalid_request("slot agents must be an array"))?;
    let mut tiers = Vec::with_capacity(agents.len());
    for agent in agents {
        if !agent.is_object() {
            return Err(OpsError::invalid_request(
                "slot agents must contain objects",
            ));
        }
        let tier = agent["tier"]
            .as_str()
            .ok_or_else(|| OpsError::invalid_request("agent tier must be a string"))?;
        for field in ["id", "name", "luna_fallback"] {
            required(agent, field)?;
        }
        tiers.push(tier);
    }
    // Python's stable sort keeps slot order inside each tier group, so core
    // agents consume the first ranks and repeated runs stay reproducible.
    let mut order: Vec<usize> = (0..agents.len()).collect();
    order.sort_by_key(|&index| tiers[index] != "core");
    let mut targets: Vec<Option<Value>> = vec![None; agents.len()];
    let mut rank = 0_usize;
    for &index in &order {
        if tiers[index] == "luna_pinned" || top.is_empty() {
            continue;
        }
        let model = top[rank % top.len()]["model"]
            .as_str()
            .ok_or_else(|| OpsError::invalid_request("model must be a string"))?;
        targets[index] = Some(free_profile(model, Some(&agents[index])));
        rank += 1;
    }
    let no_passing_model = top.is_empty();
    let mut plan = Vec::with_capacity(agents.len());
    for (index, agent) in agents.iter().enumerate() {
        let fallback = required(agent, "luna_fallback")?.clone();
        let (target, reason) = if tiers[index] == "luna_pinned" {
            (fallback, "luna_pinned_review_gate")
        } else if no_passing_model {
            (fallback, "no_passing_model_restore_luna")
        } else {
            (targets[index].clone().unwrap_or(fallback), "weekly_rank")
        };
        plan.push(json!({
            "id": &agent["id"],
            "name": &agent["name"],
            "tier": &agent["tier"],
            "target": target,
            "reason": reason,
        }));
    }
    Ok(Value::Array(plan))
}

/// The shared exhaustion TTL that both weekly selection and runtime health read:
/// only a model whose stamp is readable and younger than the TTL stays active.
/// The model value is returned exactly as the state document wrote it.
pub fn active_exhausted(state: &Value, now: &str) -> Result<Value, OpsError> {
    let now = timestamp::parse(now).ok_or_else(|| {
        OpsError::invalid_request("now must be an offset-bearing RFC 3339 timestamp")
    })?;
    let models = match state.get("exhausted_models") {
        None | Some(Value::Null) => return Ok(json!({})),
        Some(Value::Object(models)) => models,
        Some(_) => {
            return Err(OpsError::invalid_request(
                "exhausted_models must be an object",
            ))
        }
    };
    let ttl = Duration::seconds(EXHAUSTION_TTL_SECONDS);
    let mut active = Map::new();
    for (model, at) in models {
        let Some(stamp) = at.as_str().and_then(timestamp::parse) else {
            continue;
        };
        // Python compares the aware `now` difference with `<`, so a stamp
        // exactly one TTL old has already expired.
        if now - stamp < ttl {
            active.insert(model.clone(), at.clone());
        }
    }
    Ok(Value::Object(active))
}

/// Dispatch a single JSON request without consulting any external state.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    let object = |field: &str| {
        request
            .get(field)
            .filter(|value| value.is_object())
            .ok_or_else(|| OpsError::invalid_request(format!("{field} must be an object")))
    };
    match request["op"].as_str() {
        Some("zero_cost") => Ok(json!(zero_cost(object("meta")?))),
        Some("passing") => Ok(json!(passing(object("row")?))),
        Some("ranking_key") => Ok(ranking_key(object("row")?)?.json()),
        Some("winners") => {
            let rows = request["models"]
                .as_array()
                .ok_or_else(|| OpsError::invalid_request("models must be an array"))?;
            Ok(json!(winners(rows)?))
        }
        Some("free_runtime_id") => Ok(json!(free_runtime_id(optional_agent(&request)?))),
        Some("free_profile") => {
            let model = request["model"]
                .as_str()
                .ok_or_else(|| OpsError::invalid_request("model must be a string"))?;
            Ok(free_profile(model, optional_agent(&request)?))
        }
        Some("assignment") => {
            let exclude = match request.get("exclude") {
                None => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                Some(_) => return Err(OpsError::invalid_request("exclude must be an array")),
            };
            assignment(object("slot")?, object("ranking")?, &exclude)
        }
        Some("active_exhausted") => {
            let now = request["now"]
                .as_str()
                .ok_or_else(|| OpsError::invalid_request("now must be a string"))?;
            active_exhausted(object("state")?, now)
        }
        _ => Err(OpsError::invalid_request("unknown ranking operation")),
    }
}
