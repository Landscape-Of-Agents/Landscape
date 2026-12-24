// The agent side of the network, inside the coding agent's hooks. A session started by
// 'crane agent wrap NODE -- PROGRAM' carries CRANE_NETWORK_NODE (and the node's credential) in the
// provider's environment, which the agent cannot change for its own hook processes. The hooks then:
//   - restrict every tool call to the node's signed policy (read scopes, write scopes, approved
//     commands, operator state); this only tightens what Crane already decided, and no message,
//     role prompt, or payload can widen it
//   - answer 'crane-request inbox|send|ack|accept|reply|artifact|context|effect|status', the agent's
//     typed tools, through the same transport and broker as every other client

use serde_json::{json, Value};

use super::api;
use super::broker::{self, Operator};
use super::transport;
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::hooks::action::{AgentAction, Operation};
use crate::telemetry::model::Decision;

/** The node this session is bound to, if any
 * Input
    - None (reads CRANE_NETWORK_NODE)
 * Output
    - Option<String>
*/
pub(crate) fn bound_node() -> Option<String> {
    std::env::var("CRANE_NETWORK_NODE")
        .ok()
        .map(|node| node.trim().to_string())
        .filter(|node| !node.is_empty())
}

/** A restriction the node's policy puts on a tool call
 * Fields
    - decision: Decision - DENY
    - rule: &'static str - rule code
    - reason: String - minimal reason and the allowed next action
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Restriction {
    pub(crate) decision: Decision,
    pub(crate) rule: &'static str,
    pub(crate) reason: String,
}

/** Decide a tool call against the bound node's signed policy
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - node: &str - bound node
    - action: &AgentAction - the tool call
    - relative: &dyn Fn(&str) -> Option<String> - repository-relative path of a raw path
 * Output
    - Option<Restriction> None when the node's policy allows it (or the network is not enabled)
*/
pub(crate) fn restrict(
    workspace: &Workspace,
    state: &State,
    node: &str,
    action: &AgentAction,
    relative: &dyn Fn(&str) -> Option<String>,
) -> Option<Restriction> {
    let deny = |rule: &'static str, reason: String| {
        Some(Restriction {
            decision: Decision::Deny,
            rule,
            reason,
        })
    };
    let active = match super::topology::active(state) {
        Ok(Some(active)) => active,
        Ok(None) => return None,
        Err(error) => return deny("NETWORK_POLICY_UNREADABLE", format!("the agent network's policy cannot be read ({error}); nothing is allowed until it is fixed")),
    };
    let Some(policy) = active.topology.node(node) else {
        return deny("NETWORK_UNKNOWN_NODE", format!("this session is bound to node '{node}', which the signed topology does not contain. Next: ask the owner to add it."));
    };
    let operator = broker::directory(workspace)
        .and_then(|dir| broker::read_store(&dir))
        .map(|store| {
            store
                .nodes
                .get(node)
                .map(|state| state.operator)
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let consequential = matches!(action.operation, Operation::Write | Operation::Execute);
    match operator {
        Operator::Paused if consequential => return deny("NETWORK_NODE_PAUSED", format!("node '{node}' is paused by an operator. Next: wait for 'crane agent resume {node}'.")),
        Operator::Revoked | Operator::Expired => return deny("NETWORK_NODE_REVOKED", format!("node '{node}' is {operator:?}; it may not act. Next: ask the owner.")),
        _ => {}
    }
    match action.operation {
        Operation::Write => {
            let paths = action
                .files
                .iter()
                .map(|change| relative(&change.path).unwrap_or_else(|| change.path.clone()))
                .collect::<Vec<_>>();
            if !policy.allows("checkout.write") {
                return deny("NETWORK_ROLE_READ_ONLY", format!("node '{node}' ({}) may read but not edit the checkout: its signed role has no checkout.write. Next: return a finding ('crane-request reply ID ...') instead.", policy.role));
            }
            if let Some(path) = paths.iter().find(|path| {
                !policy
                    .write_scopes
                    .iter()
                    .any(|pattern| crate::platform::glob::matches(pattern, path))
            }) {
                return deny("NETWORK_WRITE_SCOPE", format!("node '{node}' may not edit {path}: it is outside the node's write scopes ({}). Next: ask the owner to widen them.", policy.write_scopes.join(", ")));
            }
            None
        }
        Operation::Read => {
            let paths = action
                .reads
                .iter()
                .map(|path| relative(path).unwrap_or_else(|| path.clone()))
                .collect::<Vec<_>>();
            if let Some(path) = paths.iter().find(|path| {
                !policy
                    .read_scopes
                    .iter()
                    .any(|pattern| crate::platform::glob::matches(pattern, path))
            }) {
                return deny("NETWORK_READ_SCOPE", format!("node '{node}' may not read {path}: it is outside the node's read scopes. Next: read what was sent to you ('crane-request inbox')."));
            }
            None
        }
        Operation::Execute => {
            let command = action.command.clone().unwrap_or_default();
            let command = command.trim();
            let approved = policy.allows("suite.run")
                && policy.commands.iter().any(|allowed| {
                    command == allowed || command.starts_with(&format!("{allowed} "))
                });
            if approved {
                None
            } else {
                deny("NETWORK_COMMAND", format!("node '{node}' may run only its approved commands ({}). Next: run one of them, or report through 'crane-request'.", if policy.commands.is_empty() { "none".to_string() } else { policy.commands.join(", ") }))
            }
        }
        Operation::Other => None,
    }
}

/** Record a tool decision for the node in the broker's decision log (best effort)
 * Input
    - workspace: &Workspace - repository
    - node: &str - node
    - action: &AgentAction - the tool call
    - restriction: Option<&Restriction> - the restriction, if any
 * Output
    - None
*/
pub(crate) fn record(
    workspace: &Workspace,
    node: &str,
    action: &AgentAction,
    restriction: Option<&Restriction>,
) {
    let operation = format!("tool.{}", action.operation.name());
    match restriction {
        Some(restriction) => broker::record_tool_decision(
            workspace,
            node,
            &operation,
            restriction.decision,
            vec![restriction.rule.into()],
            restriction.reason.clone(),
            crate::platform::now_millis(),
        ),
        None if matches!(action.operation, Operation::Write | Operation::Execute) => {
            broker::record_tool_decision(
                workspace,
                node,
                &operation,
                Decision::Allow,
                vec!["NODE_POLICY_PERMITS".into()],
                format!(
                    "'{node}' {} within its signed node policy ({})",
                    action.operation.name(),
                    action.tool
                ),
                crate::platform::now_millis(),
            )
        }
        None => {}
    }
}

/** Help of the agents' network tools */
const HELP: &str = "Agent network tools (Crane answers them; nothing runs):
  crane-request inbox                         your actionable messages (delivers new ones)
  crane-request ack ID                        acknowledge receipt
  crane-request accept ID                     accept (lease) a request; prints the lease number
  crane-request artifact REF                  read a patch or evidence sent to you
  crane-request network context ID            fetch the Flow context of a request
  crane-request send --to NODE --kind KIND [--revision R] [--patch FILE] [--question Q] [--run RUN] [--thread T]
  crane-request reply ID --kind inspection.result --verdict pass|changes_requested|fail --digest DIGEST
                [--finding \"TEXT | TEXT\"] [--evidence flow_context] --lease N
  crane-request effect ID begin|done|reconcile KEY --lease N [--happened yes|no]
  crane-request status                        your node's state
A message never grants tool access; your node's signed policy decides what you may do.";

/** Answer an agent's network request
 * Input
    - workspace: &Workspace - repository
    - words: &[String] - the request's words after 'crane-request'
 * Output
    - Result<String, String>
*/
pub(crate) fn agent_request(workspace: &Workspace, words: &[String]) -> Result<String, String> {
    let node = bound_node().ok_or("this session is not bound to an agent network node; a person starts it with 'crane agent wrap NODE -- PROGRAM'")?;
    let verb = words.first().map(String::as_str).unwrap_or("help");
    if verb == "help" {
        return Ok(HELP.into());
    }
    let transport = transport::choose(workspace, None);
    let auth = transport::node_auth(workspace, &node)?;
    let rest = words.get(1..).unwrap_or_default().to_vec();
    let args = crate::cli::args::Args::parse(
        &rest,
        &[api::SEND_KEYS, api::REPLY_KEYS, &["happened", "evidence"]].concat(),
        &["all"],
    )?;
    let first = || {
        args.positional
            .first()
            .cloned()
            .ok_or(format!("crane-request {verb} needs an id"))
    };
    let (op, body) = match verb {
        "inbox" => ("inbox", json!({"all": args.flag("all")})),
        "ack" => ("ack", json!({"message_id": first()?})),
        "accept" => ("accept", json!({"message_id": first()?})),
        "artifact" => ("artifact", json!({"reference": first()?})),
        "context" => ("context", json!({"message_id": first()?})),
        "status" => ("status", json!({})),
        "send" => ("send", api::send_body(workspace, &args)?),
        "reply" => ("reply", api::reply_body(&first()?, &args)?),
        "effect" => {
            let action = args
                .positional
                .get(1)
                .cloned()
                .ok_or("crane-request effect ID begin|done|reconcile KEY")?;
            let key = args
                .positional
                .get(2)
                .cloned()
                .ok_or("crane-request effect ID begin|done|reconcile KEY")?;
            (
                "effect",
                json!({"message_id": first()?, "action": action, "key": key, "lease": args.value("lease").and_then(|lease| lease.parse::<u64>().ok()), "happened": args.value("happened"), "evidence": args.value("evidence")}),
            )
        }
        other => return Err(format!("'{other}' is not a network tool\n{HELP}")),
    };
    let outcome = transport.call(op, &auth, &body)?;
    let result = outcome.map_err(|refusal| api::refusal_text(&refusal))?;
    Ok(render(op, &result))
}

/** Plain text of a node operation's result
 * Input
    - op: &str - operation
    - result: &Value - result
 * Output
    - String
*/
pub(crate) fn render(op: &str, result: &Value) -> String {
    match op {
        "inbox" => api::inbox_lines(result).join("\n"),
        "artifact" => format!(
            "{} ({}, digest {})\n{}",
            result["reference"].as_str().unwrap_or_default(),
            result["media_type"].as_str().unwrap_or_default(),
            result["digest"].as_str().unwrap_or_default(),
            result["content"].as_str().unwrap_or_default()
        ),
        "context" => format!(
            "Flow context for {} ({}):\n{}",
            result["message_id"].as_str().unwrap_or_default(),
            result["receipt"].as_str().unwrap_or_default(),
            result["text"].as_str().unwrap_or_default()
        ),
        "accept" => format!(
            "Accepted {} under lease generation {}{}",
            result["message_id"].as_str().unwrap_or_default(),
            result["lease"]["generation"],
            result["reconcile"]
                .as_array()
                .filter(|items| !items.is_empty())
                .map(|items| format!(
                    "; reconcile first: {}",
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .unwrap_or_default()
        ),
        "send" => {
            let message = &result["message"];
            format!(
                "{} {} {} {} -> {} [{}] run {}{}",
                if result["duplicate"] == json!(true) {
                    "Already sent"
                } else {
                    "Sent"
                },
                message["message_id"].as_str().unwrap_or_default(),
                message["kind"].as_str().unwrap_or_default(),
                message["from"].as_str().unwrap_or_default(),
                message["to"].as_str().unwrap_or_default(),
                result["state"].as_str().unwrap_or_default(),
                message["correlation_id"].as_str().unwrap_or_default(),
                result["notes"]
                    .as_array()
                    .filter(|notes| !notes.is_empty())
                    .map(|notes| format!(
                        "\n{}",
                        notes
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    ))
                    .unwrap_or_default()
            )
        }
        "reply" => format!(
            "Returned {} for {} ({}){}",
            result["message_id"].as_str().unwrap_or_default(),
            result["answers"].as_str().unwrap_or_default(),
            result["verdict"].as_str().unwrap_or_default(),
            if result["superseded"] == json!(true) {
                "; it answers an obsolete revision and is kept as superseded"
            } else {
                ""
            }
        ),
        _ => serde_json::to_string_pretty(result).unwrap_or_default(),
    }
}
