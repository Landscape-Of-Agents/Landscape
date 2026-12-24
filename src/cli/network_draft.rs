// Editing the agent network draft one piece at a time: 'crane network node|edge|join add|set|remove'
// and the shapes of 'crane network init --preset pipeline|ring|fanout|blank'. Every edit writes
// .crane/drafts/network.json and prints the validation findings of the result; nothing is signed or
// active until an admin approves the draft ('crane network approve'). The VS Code node editor runs
// these same commands.

use serde_json::json;

use super::args::Args;
use super::protocol::{finish, parse, Response, Status};
use crate::governance::workspace::Workspace;
use crate::network::model::{self, Activation, DeliveryMode, Join, JoinMode, Kind, Topology};
use crate::network::shapes::{self, ShapeOptions};
use crate::network::topology;
use crate::network::validate;
use crate::platform::{actor, now_unix};

/** Split a comma-separated option into trimmed, non-empty items
 * Input
    - value: Option<String> - the option
 * Output
    - Option<Vec<String>>
*/
fn list(value: Option<String>) -> Option<Vec<String>> {
    value.map(|text| {
        text.split(',')
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect()
    })
}

/** Parse message kinds
 * Input
    - items: &[String] - kind names
 * Output
    - Result<Vec<Kind>, String>
*/
fn kinds(items: &[String]) -> Result<Vec<Kind>, String> {
    items.iter().map(|item| Kind::parse(item)).collect()
}

/** Parse a whole number option
 * Input
    - args: &Args - options
    - key: &str - option
 * Output
    - Result<Option<u32>, String>
*/
fn number(args: &Args, key: &str) -> Result<Option<u32>, String> {
    args.value(key)
        .map(|value| {
            value
                .parse::<u32>()
                .map_err(|_| format!("--{key} takes a whole number, not '{value}'"))
        })
        .transpose()
}

/** The draft; without one, a copy of the active network to edit (an admin approves the result);
 * without either, an error saying how to start one
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<Topology, String>
*/
fn draft(workspace: &Workspace) -> Result<Topology, String> {
    if let Some(draft) = topology::draft(workspace)? {
        return Ok(draft);
    }
    let state = crate::governance::state::State::load(workspace)?;
    topology::active(&state)?.map(|active| active.topology).ok_or_else(|| {
        "there is no draft; start one with 'crane network init --preset review|pipeline|ring|fanout|blank'".into()
    })
}

/** Save the draft and answer with its validation
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options
    - command: &str - command name
    - draft: &Topology - the edited draft
    - summary: String - what changed
 * Output
    - Result<(), String>
*/
fn save(
    workspace: &Workspace,
    args: &Args,
    command: &str,
    draft: &Topology,
    summary: String,
) -> Result<(), String> {
    topology::save_draft(workspace, draft)?;
    let findings = validate::validate(draft, now_unix());
    let errors = findings
        .iter()
        .filter(|finding| finding.severity == "error")
        .count();
    let mut lines = findings
        .iter()
        .map(|finding| {
            format!(
                "{} {}: {}{}",
                finding.severity,
                finding.code,
                finding.message,
                if finding.path.is_empty() {
                    String::new()
                } else {
                    format!(" (path {})", finding.path.join(" -> "))
                }
            )
        })
        .collect::<Vec<_>>();
    lines.push(if errors == 0 {
        format!(
            "the draft validates (policy version {}); review it with 'crane network diff'",
            draft.policy_version()
        )
    } else {
        format!("{errors} error(s) to fix before the draft can be approved")
    });
    let response = Response::new(command, Status::Ok, summary)
        .reasons([if errors == 0 { "DRAFT_VALID" } else { "DRAFT_INVALID" }])
        .data(json!({"draft": draft, "findings": findings, "valid": errors == 0, "policy_version": draft.policy_version()}));
    finish(args, response, &lines)
}

/** 'crane network init --preset pipeline|ring|fanout|blank --nodes a,b,c'
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options (preset, nodes, provider, laps, write, task, tenant, owner, force)
 * Output
    - Result<(), String>
*/
pub(crate) fn init_shape(workspace: &Workspace, args: &Args) -> Result<(), String> {
    let shape = args.value("preset").unwrap_or_default();
    let provider = args.value("provider").unwrap_or_else(|| "local".into());
    if !model::PROVIDERS.contains(&provider.as_str()) {
        return Err(format!(
            "--provider '{provider}'; known: {}",
            model::PROVIDERS.join(", ")
        ));
    }
    let options = ShapeOptions {
        tenant_id: args.value("tenant").unwrap_or_else(|| "default".into()),
        repository_id: workspace.repository_id.clone(),
        task_id: args.value("task"),
        owner: args.value("owner").unwrap_or_else(actor),
        nodes: list(args.value("nodes")).unwrap_or_default(),
        provider,
        write_scopes: list(args.value("write")).unwrap_or_default(),
        laps: number(args, "laps")?
            .or(number(args, "revisions")?)
            .unwrap_or(2),
    };
    let built = shapes::build(&shape, &options)?;
    save(
        workspace,
        args,
        "network.init",
        &built,
        format!(
            "{shape} draft written to .crane/{} with {} node(s) and {} edge(s); nothing is active until an admin approves it",
            topology::DRAFT_FILE,
            built.nodes.len(),
            built.edges.len()
        ),
    )
}

/** Keys 'crane network node add|set' accepts */
const NODE_KEYS: &[&str] = &[
    "role",
    "provider",
    "owner",
    "ops",
    "read",
    "write",
    "commands",
    "subscribes",
    "activation",
    "evidence",
    "parent",
    "max-messages",
];

/** 'crane network node add|set|remove ID ...'
 * Input
    - verb: &str - add, set, or remove
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
pub(crate) fn node(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, NODE_KEYS, &[])?;
    let workspace = Workspace::locate()?;
    let mut topology = draft(&workspace)?;
    let id = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane network node {verb} ID"))?;
    let summary = match verb {
        "remove" => {
            let removed = shapes::remove_node(&mut topology, &id)?;
            format!(
                "removed node {id}{}",
                if removed.is_empty() {
                    String::new()
                } else {
                    format!(" with {}", removed.join(", "))
                }
            )
        }
        "add" | "set" => {
            let exists = topology.node(&id).is_some();
            if verb == "add" && exists {
                return Err(format!(
                    "'{id}' is already a node; change it with 'crane network node set {id} ...'"
                ));
            }
            if verb == "set" && !exists {
                return Err(format!(
                    "'{id}' is not a node; add it with 'crane network node add {id} ...'"
                ));
            }
            if verb == "add" {
                if id.is_empty() || id.starts_with("fleet:") || id.contains('/') || id.contains(' ')
                {
                    return Err("a node id is a short name without spaces, '/' or 'fleet:'".into());
                }
                let role = args.value("role").unwrap_or_else(|| "worker".into());
                let owner = args.value("owner").unwrap_or_else(actor);
                let write = list(args.value("write")).unwrap_or_default();
                topology
                    .nodes
                    .push(shapes::worker(&id, &role, "local", &owner, &write));
            }
            let node = topology
                .nodes
                .iter_mut()
                .find(|node| node.id == id)
                .expect("present");
            if let Some(role) = args.value("role") {
                node.role = role;
            }
            if let Some(provider) = args.value("provider") {
                if !model::PROVIDERS.contains(&provider.as_str()) {
                    return Err(format!(
                        "--provider '{provider}'; known: {}",
                        model::PROVIDERS.join(", ")
                    ));
                }
                node.provider = provider;
            }
            if let Some(owner) = args.value("owner") {
                node.owner = owner;
            }
            if let Some(ops) = list(args.value("ops")) {
                node.operations = ops;
            }
            if let Some(read) = list(args.value("read")) {
                node.read_scopes = read;
            }
            if let Some(write) = list(args.value("write")) {
                node.write_scopes = write;
            }
            if let Some(commands) = args.value("commands") {
                node.commands = commands
                    .split(';')
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect();
            }
            if let Some(subscribes) = list(args.value("subscribes")) {
                node.subscribes = kinds(&subscribes)?;
            }
            if let Some(evidence) = list(args.value("evidence")) {
                node.result_evidence = evidence;
            }
            if let Some(parent) = args.value("parent") {
                node.parent = (!parent.is_empty() && parent != "none").then_some(parent);
            }
            if let Some(max) = number(&args, "max-messages")? {
                node.budgets.max_messages = max;
            }
            if let Some(activation) = args.value("activation") {
                node.activation = match activation.as_str() {
                    "hold" => Activation::Hold,
                    "wake" => Activation::Wake,
                    other => return Err(format!("--activation is hold or wake, not '{other}'")),
                };
            }
            format!(
                "{} node {id}",
                if verb == "add" { "added" } else { "changed" }
            )
        }
        other => {
            return Err(format!(
                "crane network node add|set|remove ID, not '{other}'"
            ))
        }
    };
    save(
        &workspace,
        &args,
        &format!("network.node.{verb}"),
        &topology,
        summary,
    )
}

/** 'crane network limits [--max-hops N] [--max-per-thread N] [--deadline SECONDS]
 * [--completes-on A,B]': the run budgets of the draft, and which nodes' passing completion finishes
 * a run
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
pub(crate) fn limits(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &["max-hops", "max-per-thread", "deadline", "completes-on"],
        &[],
    )?;
    let workspace = Workspace::locate()?;
    let mut topology = draft(&workspace)?;
    if let Some(value) = number(&args, "max-hops")? {
        topology.limits.max_hops = value;
    }
    if let Some(value) = number(&args, "max-per-thread")? {
        topology.limits.max_messages_per_thread = value;
    }
    if let Some(value) = number(&args, "deadline")? {
        topology.limits.deadline_seconds = u64::from(value);
    }
    if let Some(nodes) = args.value("completes-on") {
        topology.completes_on = if nodes == "any" {
            Vec::new()
        } else {
            list(Some(nodes)).unwrap_or_default()
        };
    }
    let summary = format!(
        "runs: at most {} hops, {} messages per thread, {} s; finished by a passing completion from {}",
        topology.limits.max_hops,
        topology.limits.max_messages_per_thread,
        topology.limits.deadline_seconds,
        if topology.completes_on.is_empty() { "any node".to_string() } else { topology.completes_on.join(" or ") }
    );
    save(&workspace, &args, "network.limits", &topology, summary)
}

/** Keys 'crane network edge add|set' accepts */
const EDGE_KEYS: &[&str] = &[
    "from",
    "to",
    "kinds",
    "intent",
    "bound",
    "counts",
    "condition",
    "delivery",
];

/** 'crane network edge add|set|remove ID ...'
 * Input
    - verb: &str - add, set, or remove
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
pub(crate) fn edge(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        EDGE_KEYS,
        &[
            "prerequisite",
            "no-prerequisite",
            "no-bound",
            "with-results",
        ],
    )?;
    let workspace = Workspace::locate()?;
    let mut topology = draft(&workspace)?;
    let id = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane network edge {verb} ID"))?;
    let summary = match verb {
        "remove" => {
            let before = topology.edges.len();
            topology.edges.retain(|edge| edge.id != id);
            if topology.edges.len() == before {
                return Err(format!("'{id}' is not an edge of the draft"));
            }
            format!("removed edge {id}")
        }
        "add" | "set" => {
            let exists = topology.edges.iter().any(|edge| edge.id == id);
            if verb == "add" && exists {
                return Err(format!(
                    "'{id}' is already an edge; change it with 'crane network edge set {id} ...'"
                ));
            }
            if verb == "set" && !exists {
                return Err(format!("'{id}' is not an edge; add it with 'crane network edge add {id} --from A --to B'"));
            }
            if verb == "add" {
                let (Some(from), Some(to)) = (args.value("from"), args.value("to")) else {
                    return Err("crane network edge add ID --from NODE --to NODE [--kinds K,K] [--bound N --counts VERDICT|*] [--delivery auto|hold]".into());
                };
                let mut edge = shapes::work_edge(&from, &to, None);
                edge.id = id.clone();
                topology.edges.push(edge);
                if args.flag("with-results") {
                    let mut back = shapes::result_edge(&to, &from, 2);
                    back.id = format!("{id}-result");
                    topology.edges.push(back);
                }
            }
            let edge = topology
                .edges
                .iter_mut()
                .find(|edge| edge.id == id)
                .expect("present");
            if let Some(from) = args.value("from") {
                edge.from = from;
            }
            if let Some(to) = args.value("to") {
                edge.to = to;
            }
            if let Some(items) = list(args.value("kinds")) {
                edge.kinds = kinds(&items)?;
            }
            if let Some(intent) = args.value("intent") {
                edge.intent = intent;
            }
            if let Some(condition) = args.value("condition") {
                edge.condition =
                    (!condition.is_empty() && condition != "none").then_some(condition);
            }
            if args.flag("prerequisite") {
                edge.prerequisite = true;
            }
            if args.flag("no-prerequisite") {
                edge.prerequisite = false;
            }
            if args.flag("no-bound") {
                edge.bound = None;
            }
            if let Some(max) = number(&args, "bound")? {
                let counts = args.value("counts").unwrap_or_else(|| "*".into());
                edge.bound = Some(shapes::bound(max, &counts));
            } else if let Some(counts) = args.value("counts") {
                let bound = edge
                    .bound
                    .as_mut()
                    .ok_or("--counts needs a bound: give --bound N too")?;
                bound.counts_verdict = counts;
            }
            if let Some(delivery) = args.value("delivery") {
                edge.delivery = match delivery.as_str() {
                    "auto" => DeliveryMode::Auto,
                    "hold" => DeliveryMode::Hold,
                    other => return Err(format!("--delivery is auto or hold, not '{other}'")),
                };
            }
            format!(
                "{} edge {id} ({} -> {})",
                if verb == "add" { "added" } else { "changed" },
                edge.from,
                edge.to
            )
        }
        other => {
            return Err(format!(
                "crane network edge add|set|remove ID, not '{other}'"
            ))
        }
    };
    save(
        &workspace,
        &args,
        &format!("network.edge.{verb}"),
        &topology,
        summary,
    )
}

/** 'crane network join add|remove ID ...': a gate that holds a node's work until results arrive
 * Input
    - verb: &str - add or remove
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
pub(crate) fn join(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["node", "from", "mode", "quorum", "verdict"], &[])?;
    let workspace = Workspace::locate()?;
    let mut topology = draft(&workspace)?;
    let id = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane network join {verb} ID"))?;
    let summary = match verb {
        "remove" => {
            let before = topology.joins.len();
            topology.joins.retain(|join| join.id != id);
            if topology.joins.len() == before {
                return Err(format!("'{id}' is not a join of the draft"));
            }
            format!("removed join {id}")
        }
        "add" => {
            if topology.joins.iter().any(|join| join.id == id) {
                return Err(format!("'{id}' is already a join"));
            }
            let (Some(node), Some(from)) = (args.value("node"), list(args.value("from"))) else {
                return Err("crane network join add ID --node NODE --from A,B [--mode all|any|quorum] [--quorum N] [--verdict pass]".into());
            };
            let mode = match args.value("mode").as_deref().unwrap_or("all") {
                "all" => JoinMode::All,
                "any" => JoinMode::Any,
                "quorum" => JoinMode::Quorum,
                other => return Err(format!("--mode is all, any, or quorum, not '{other}'")),
            };
            topology.joins.push(Join {
                id: id.clone(),
                node: node.clone(),
                mode,
                from,
                quorum: number(&args, "quorum")?,
                verdict: args.value("verdict").unwrap_or_else(|| "pass".into()),
            });
            format!("added join {id}: '{node}' waits for its results")
        }
        other => return Err(format!("crane network join add|remove ID, not '{other}'")),
    };
    save(
        &workspace,
        &args,
        &format!("network.join.{verb}"),
        &topology,
        summary,
    )
}
