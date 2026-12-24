// Model recommendations for a node, after its first finished run. Crane never switches a model by
// itself: it shows the recommendation, why, what it would save or cost, and the command a person
// runs ('crane agent switch NODE --model M --reason TEXT').
//
// What it weighs, per node:
//   - outcome quality in the runs it took part in: runs completed or failed, refusals of its own
//     actions, leases it lost, failures it reported, revisions it was asked for, and sessions that
//     exited with an error;
//   - what its sessions used, as the provider's CLI reported it: tokens, cost, and time;
//   - the organization's model ladder (.crane/flows.json tags strong, frontier, light), the same
//     ladder subagents follow.
//
// The rule: a node with clean outcomes is recommended the next lighter available model of its
// provider; a node with problems, the next stronger one. A model already tried on this node with
// at least as good outcomes and a lower cost per session wins over the ladder step. Savings come
// from observed sessions of both models first, then from token prices a person entered in
// .crane/network-prices.json, and are otherwise "unknown" (never guessed). Confidence grows with
// the number of finished runs: 1 low, 2 to 4 medium, 5 or more high.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::adapter::Settings;
use super::model::Topology;
use crate::flow::model::{FlowBook, ModelEntry, Tag};
use crate::governance::workspace::Workspace;

/** The unsigned token prices a person may enter, in .crane/ */
pub(crate) const PRICES_FILE: &str = "network-prices.json";

/** Price of one model per million tokens
 * Fields
    - input_per_million: f64 - USD per million input tokens
    - output_per_million: f64 - USD per million output tokens
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Price {
    pub(crate) input_per_million: f64,
    pub(crate) output_per_million: f64,
}

/** Prices by model id (empty when the file is missing)
 * Input
    - workspace: &Workspace - repository
 * Output
    - BTreeMap<String, Price>
*/
pub(crate) fn prices(workspace: &Workspace) -> BTreeMap<String, Price> {
    std::fs::read_to_string(workspace.file(PRICES_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| serde_json::from_value(value["models"].clone()).ok())
        .unwrap_or_default()
}

/** Averages of one model's sessions on one node
 * Fields
    - sessions: usize - sessions
    - input_tokens: Option<f64> - mean input tokens of sessions that reported them
    - output_tokens: Option<f64> - mean output tokens
    - cost_usd: Option<f64> - mean reported cost
    - seconds: f64 - mean duration
    - failed_exits: usize - sessions that exited with an error
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Observed {
    pub(crate) sessions: usize,
    pub(crate) input_tokens: Option<f64>,
    pub(crate) output_tokens: Option<f64>,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) seconds: f64,
    pub(crate) failed_exits: usize,
}

/** Mean of the values present
 * Input
    - values: impl Iterator<Item = Option<f64>> - values
 * Output
    - Option<f64>
*/
fn mean(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let present = values.flatten().collect::<Vec<_>>();
    (!present.is_empty()).then(|| present.iter().sum::<f64>() / present.len() as f64)
}

/** Group a node's sessions by model and average them
 * Input
    - sessions: &[Value] - the node's sessions (broker Session as JSON)
 * Output
    - BTreeMap<String, Observed> - by model ("default" when the CLI's default was used)
*/
pub(crate) fn observed(sessions: &[Value]) -> BTreeMap<String, Observed> {
    let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for session in sessions {
        groups
            .entry(session["model"].as_str().unwrap_or("default").to_string())
            .or_default()
            .push(session);
    }
    groups
        .into_iter()
        .map(|(model, items)| {
            let seconds = items
                .iter()
                .map(|item| {
                    item["ended_at"]
                        .as_u64()
                        .unwrap_or(0)
                        .saturating_sub(item["started_at"].as_u64().unwrap_or(0))
                        as f64
                        / 1000.0
                })
                .sum::<f64>()
                / items.len() as f64;
            let observed = Observed {
                sessions: items.len(),
                input_tokens: mean(items.iter().map(|item| item["input_tokens"].as_f64())),
                output_tokens: mean(items.iter().map(|item| item["output_tokens"].as_f64())),
                cost_usd: mean(items.iter().map(|item| item["cost_usd"].as_f64())),
                seconds,
                failed_exits: items
                    .iter()
                    .filter(|item| item["exit_code"].as_i64().is_some_and(|code| code != 0))
                    .count(),
            };
            (model, observed)
        })
        .collect()
}

/** Cost per session of a model: what its sessions reported, else its tokens at a person's prices
 * Input
    - model: &str - model
    - seen: Option<&Observed> - its observed sessions
    - tokens: Option<(f64, f64)> - input and output tokens to price when it was not observed
    - prices: &BTreeMap<String, Price> - prices
 * Output
    - Option<(f64, &'static str)> - cost and its basis (observed or priced)
*/
fn cost(
    model: &str,
    seen: Option<&Observed>,
    tokens: Option<(f64, f64)>,
    prices: &BTreeMap<String, Price>,
) -> Option<(f64, &'static str)> {
    if let Some(cost) = seen.and_then(|seen| seen.cost_usd) {
        return Some((cost, "observed"));
    }
    let price = prices.get(model)?;
    let (input, output) = seen
        .and_then(|seen| Some((seen.input_tokens?, seen.output_tokens?)))
        .or(tokens)?;
    Some((
        input / 1e6 * price.input_per_million + output / 1e6 * price.output_per_million,
        "priced",
    ))
}

/** The first available model of a provider with a tag, in the organization's order
 * Input
    - book: &FlowBook - models
    - provider: &str - provider
    - tag: Tag - tag
 * Output
    - Option<&ModelEntry>
*/
fn with_tag<'a>(book: &'a FlowBook, provider: &str, tag: Tag) -> Option<&'a ModelEntry> {
    book.models
        .iter()
        .find(|entry| entry.provider == provider && entry.available && entry.tag == Some(tag))
}

/** The next stronger tag, or None from strong
 * Input
    - tag: Tag - tag
 * Output
    - Option<Tag>
*/
fn stronger(tag: Tag) -> Option<Tag> {
    match tag {
        Tag::Strong => None,
        Tag::Frontier => Some(Tag::Strong),
        Tag::Light => Some(Tag::Frontier),
    }
}

/** Recommend a model for every node (or one)
 * Input
    - topology: &Topology - topology
    - quality: &Value - {nodes: {ID: {runs, finished, completed, failed, denials, lease_lost,
      failures, revisions}}} from the broker
    - sessions: &[Value] - every recorded session
    - book: &FlowBook - the organization's models
    - settings: &Settings - each node's current model
    - prices: &BTreeMap<String, Price> - token prices
    - only: Option<&str> - one node
 * Output
    - Vec<Value> - one recommendation per node
*/
pub(crate) fn recommend(
    topology: &Topology,
    quality: &Value,
    sessions: &[Value],
    book: &FlowBook,
    settings: &Settings,
    prices: &BTreeMap<String, Price>,
    only: Option<&str>,
) -> Vec<Value> {
    topology
        .nodes
        .iter()
        .filter(|node| only.is_none_or(|only| node.id == only))
        .map(|node| {
            let current = settings.nodes.get(&node.id).and_then(|entry| entry.model.clone());
            let current_name = current.clone().unwrap_or_else(|| "default".into());
            let mine = sessions.iter().filter(|session| session["node"] == json!(node.id)).cloned().collect::<Vec<_>>();
            let seen = observed(&mine);
            let q = &quality["nodes"][&node.id];
            let finished = q["finished"].as_u64().unwrap_or(0);
            let problems = ["failed", "denials", "lease_lost", "failures"].iter().map(|key| q[*key].as_u64().unwrap_or(0)).sum::<u64>()
                + q["revisions"].as_u64().unwrap_or(0).saturating_sub(1)
                + seen.get(&current_name).map_or(0, |seen| seen.failed_exits as u64);
            let clean = problems == 0 && q["completed"].as_u64().unwrap_or(0) > 0;
            let confidence = match finished {
                0 => "none",
                1 => "low",
                2..=4 => "medium",
                _ => "high",
            };
            let base = json!({
                "node": node.id, "provider": node.provider, "current": {"model": current, "observed": seen.get(&current_name)},
                "quality": q, "problems": problems, "confidence": confidence, "observed": seen,
            });
            let answer = |mut base: Value, action: &str, model: Option<&ModelEntry>, why: Vec<String>, estimate: Value| {
                base["action"] = json!(action);
                base["recommended"] = model.map_or(Value::Null, |entry| json!({"model": entry.model, "tag": entry.tag}));
                base["why"] = json!(why);
                base["estimate"] = estimate;
                base["apply"] = model.map_or(Value::Null, |entry| json!(format!("crane agent switch {} --model {} --reason \"{}\"", node.id, entry.model, action.replace('_', " "))));
                base
            };
            if node.provider == "local" {
                return answer(base, "not_applicable", None, vec!["a local node runs the program a person gives it; there is no model to choose".into()], Value::Null);
            }
            if finished == 0 {
                return answer(base, "wait_for_first_run", None, vec![format!("'{}' has not finished a run yet; a recommendation follows its first finished run", node.id)], Value::Null);
            }
            let listed = book.models.iter().filter(|entry| entry.provider == node.provider).collect::<Vec<_>>();
            if listed.is_empty() {
                return answer(base, "list_models", None, vec![format!("the organization lists no {} models, so there is no ladder to move on: add them with 'crane flow models add --provider {} --model M --tag strong|frontier|light'", node.provider, node.provider)], Value::Null);
            }
            let tag = current.as_ref().and_then(|model| listed.iter().find(|entry| &entry.model == model)).and_then(|entry| entry.tag);
            let current_seen = seen.get(&current_name);
            let current_tokens = current_seen.and_then(|seen| Some((seen.input_tokens?, seen.output_tokens?)));
            let estimate = |target: &ModelEntry| -> Value {
                let now = cost(&current_name, current_seen, None, prices);
                let then = cost(&target.model, seen.get(&target.model), current_tokens, prices);
                let saving = match (now, then) {
                    (Some((now, _)), Some((then, _))) => Some(now - then),
                    _ => None,
                };
                let time = seen.get(&target.model).zip(current_seen).map(|(then, now)| now.seconds - then.seconds);
                json!({
                    "cost_per_session_now": now.map(|(value, _)| value), "cost_basis_now": now.map(|(_, basis)| basis),
                    "cost_per_session_recommended": then.map(|(value, _)| value), "cost_basis_recommended": then.map(|(_, basis)| basis),
                    "saving_per_session_usd": saving, "seconds_saved_per_session": time,
                    "tokens_per_session": current_tokens.map(|(input, output)| json!({"input": input, "output": output})),
                    "note": if saving.is_none() { "unknown: no cost was reported for both models and no price is set in .crane/network-prices.json" } else if then.is_some_and(|(_, basis)| basis == "priced") { "the recommended model's cost assumes it uses as many tokens as the current one" } else { "from observed sessions" },
                })
            };
            // A model already tried here with outcomes as good and a lower cost wins
            if clean {
                let now_cost = cost(&current_name, current_seen, None, prices).map(|(value, _)| value);
                let cheaper = listed.iter().filter(|entry| entry.available && Some(&entry.model) != current.as_ref()).filter_map(|entry| {
                    let tried = seen.get(&entry.model)?;
                    let tried_cost = tried.cost_usd?;
                    (tried.failed_exits == 0 && now_cost.is_some_and(|now| tried_cost < now)).then_some((entry, tried_cost))
                }).min_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((entry, _)) = cheaper {
                    let why = vec![format!("'{}' already ran on this node with clean outcomes and costs less per session", entry.model)];
                    return answer(base, "switch_observed_cheaper", Some(entry), why, estimate(entry));
                }
            }
            let Some(tag) = tag else {
                let lightest = [Tag::Light, Tag::Frontier, Tag::Strong].into_iter().find_map(|tag| with_tag(book, &node.provider, tag));
                let why = vec![format!("the current model ({}) is not a tagged model of the organization, so its place on the ladder is unknown", current.as_deref().unwrap_or("the CLI's default"))];
                return match (clean, lightest) {
                    (true, Some(entry)) => {
                        let mut why = why;
                        why.push(format!("outcomes were clean in {finished} finished run(s); try the lightest listed model"));
                        answer(base, "step_down", Some(entry), why, estimate(entry))
                    }
                    _ => answer(base, "tag_current_model", None, why, Value::Null),
                };
            };
            if clean {
                match tag.lighter().and_then(|lighter| with_tag(book, &node.provider, lighter)) {
                    Some(entry) => answer(base, "step_down", Some(entry), vec![
                        format!("outcomes were clean in {finished} finished run(s): no failed run, refusal, lost lease, failure, or error exit"),
                        format!("'{}' is the next lighter ({}) {} model", entry.model, entry.tag.map_or("", Tag::name), node.provider),
                    ], estimate(entry)),
                    None => answer(base, "stay", None, vec![format!("outcomes were clean, and '{}' is already the lightest available model", current_name)], Value::Null),
                }
            } else {
                let mut why = vec![format!("{problems} problem(s) in {finished} finished run(s)")];
                for key in ["failed", "denials", "lease_lost", "failures", "revisions"] {
                    if q[key].as_u64().unwrap_or(0) > 0 {
                        why.push(format!("{key}: {}", q[key]));
                    }
                }
                match stronger(tag).and_then(|stronger| with_tag(book, &node.provider, stronger)) {
                    Some(entry) => {
                        why.push(format!("'{}' is the next stronger ({}) {} model", entry.model, entry.tag.map_or("", Tag::name), node.provider));
                        answer(base, "step_up", Some(entry), why, estimate(entry))
                    }
                    None => {
                        why.push("the model is already the strongest available; look at the problems instead".into());
                        answer(base, "stay", None, why, Value::Null)
                    }
                }
            }
        })
        .collect()
}
