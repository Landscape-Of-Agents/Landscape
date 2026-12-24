// 'crane network', 'crane agent list|credential|pause|resume|drain|revoke|reroute|wrap|capabilities',
// 'crane message', 'crane inbox', and 'crane run': the terminal client of the agent network. Every
// command answers with the shared response envelope (--format json prints it as is; the text is
// rendered from the same object). Drafting writes only .crane/drafts/network.json; activation is
// signed by a person with an admin key; node commands authenticate with the node's credential; the
// administrative controls are signed admin proofs, separate from viewing.

use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use super::args::Args;
use super::protocol::{finish, parse, Response, Status};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::network::adapter;
use crate::network::api;
use crate::network::broker::{Auth, Outcome, Refusal};
use crate::network::model::{self, Kind, Preset};
use crate::network::topology;
use crate::network::transport::{self, Transport};
use crate::network::validate;
use crate::platform::{actor, now_unix};
use crate::telemetry::model::Decision;

/** Usage of the network commands */
const USAGE: &str = "usage:
  crane network init --preset review [--task ID] [--tenant ID] [--editor P] [--reviewer P] [--tester P]
                     [--write GLOB[,GLOB]] [--suite \"CMD;CMD\"] [--revisions N] [--force]
  crane network init --preset pipeline|ring|fanout|blank --nodes A,B,C [--provider P] [--laps N]
                     [--write GLOB[,GLOB]] [--task ID] [--tenant ID] [--force]
  crane network node add|set NODE [--role R] [--provider P] [--ops OP,OP] [--read G] [--write G]
                     [--commands \"CMD;CMD\"] [--subscribes K,K] [--activation hold|wake]
  crane network node remove NODE
  crane network edge add|set EDGE --from A --to B [--kinds K,K] [--bound N --counts VERDICT|*]
                     [--delivery auto|hold] [--prerequisite] [--with-results]
  crane network edge remove EDGE
  crane network limits [--max-hops N] [--max-per-thread N] [--deadline S] [--completes-on A,B|any]
  crane network join add JOIN --node N --from A,B [--mode all|any|quorum] [--quorum N] | join remove JOIN
  crane network show [--draft]
  crane network validate [--draft]
  crane network diff
  crane network simulate --from NODE --to NODE --kind KIND [--verdict V] [--grant OPS] [--draft]
  crane network approve --confirm POLICY_VERSION --reason TEXT
  crane network disable --reason TEXT
  crane network layout [--set JSON]
  crane network broker [--listen 127.0.0.1:7461] [--port-file FILE] [--tls-cert PEM --tls-key PEM]
  crane network capabilities
  crane network dead-letters
  crane network report
  crane network edges
  crane network edge hold|release EDGE --reason TEXT
  crane agent list
  crane agent credential NODE [--reinstate] [--out FILE]
  crane agent pause|resume|drain NODE --reason TEXT
  crane agent revoke NODE --reason TEXT [--yes]
  crane agent reroute NODE --to NODE --reason TEXT
  crane agent wrap NODE [--wake [--poll S] [--cooldown S] [--max-wakes N]] -- PROGRAM [ARGS...]
  crane agent run NODE [--model M] [--prompt TEXT] [--print] [--wake [--poll S] [--cooldown S] [--max-wakes N]]
  crane agent switch NODE --model M|--default [--provider P] --reason TEXT
  crane agent adapters | usage [NODE] | recommend [NODE]
  crane message usage --as NODE [--model M] [--input-tokens N] [--output-tokens N] [--cost-usd X] [--duration-ms N]
  crane message send --as NODE --to NODE --kind KIND [--revision R] [--patch FILE] [--question Q]
                     [--summary S] [--run RUN] [--thread T] [--task ID] [--key K] [--ttl S] [--due MIN]
  crane message hold|release|drop|retry ID --reason TEXT   (a person: delivery control)
  crane message redirect ID --to NODE --reason TEXT
  crane message explain ID | crane message held
  crane message ack|accept ID --as NODE
  crane message reply ID --as NODE --kind KIND --lease N [--verdict V] [--digest D]
                      [--finding \"TEXT | TEXT\"] [--evidence KIND[,KIND]] [--command CMD --exit-code N]
  crane message artifact REF --as NODE
  crane message context ID --as NODE
  crane message effect ID begin|done|reconcile KEY --as NODE --lease N [--happened yes|no]
  crane message heartbeat --as NODE [--disconnect]
  crane inbox --as NODE [--wait SECONDS] [--all]     (a node's own inbox)
  crane inbox NODE [--all]                           (operator view)
  crane run list | inspect RUN [--node NODE] | pause|resume|cancel RUN --reason TEXT
  crane run live [RUN] | watch [RUN] [--interval S] [--times N]   (where each run is now)
(every command takes --broker URL and --format json)";

/** Run 'crane network ...'
 * Input
    - args: &[String] - arguments after 'network'
 * Output
    - Result<(), String>
*/
pub(crate) fn network(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let rest = args.get(1..).unwrap_or_default();
    match words.as_slice() {
        ["init", ..] => init(rest),
        ["show", ..] => show(rest),
        ["validate", ..] => validate_command(rest),
        ["diff", ..] => diff(rest),
        ["simulate", ..] => simulate(rest),
        ["approve", ..] => approve(rest),
        ["disable", ..] => disable(rest),
        ["layout", ..] => layout(rest),
        ["broker", ..] => broker(rest),
        ["capabilities", ..] => capabilities(rest),
        ["report", ..] => report(rest),
        ["dead-letters", ..] => operator(rest, "network.dead_letters", "dead_letters", json!({})),
        ["edges", ..] => edges(rest),
        ["edge", "hold" | "release", ..] => {
            edge_control(words[1], args.get(2..).unwrap_or_default())
        }
        ["edge", verb, ..] => super::network_draft::edge(verb, args.get(2..).unwrap_or_default()),
        ["node", verb, ..] => super::network_draft::node(verb, args.get(2..).unwrap_or_default()),
        ["join", verb, ..] => super::network_draft::join(verb, args.get(2..).unwrap_or_default()),
        ["limits", ..] => super::network_draft::limits(rest),
        _ => Err(USAGE.into()),
    }
}

/** Run the network subcommands of 'crane agent'
 * Input
    - verb: &str - list, credential, pause, resume, drain, revoke, reroute, wrap, capabilities
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
pub(crate) fn agent(verb: &str, args: &[String]) -> Result<(), String> {
    match verb {
        "list" => operator(args, "agent.list", "agents", json!({})),
        "capabilities" => capabilities(args),
        "credential" => credential(args),
        "pause" | "resume" | "drain" | "revoke" | "reroute" => control(verb, args),
        "wrap" => wrap(args),
        "run" => run_node(args),
        "switch" => switch(args),
        "adapters" => adapters_view(args),
        "usage" => usage_view(args),
        "recommend" => recommend_view(args),
        _ => Err(USAGE.into()),
    }
}

/** Load the workspace and its governance state
 * Input
    - None
 * Output
    - Result<(Workspace, State), String>
*/
fn open() -> Result<(Workspace, State), String> {
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    Ok((workspace, state))
}

/** Finish a broker answer: success with a summary and lines, or a refusal with its reason code and
 * next action (exit 3, or 4 when a person's approval is required)
 * Input
    - args: &Args - options
    - command: &str - command name
    - outcome: Outcome - broker answer
    - summary: impl Fn(&Value) -> String - one line for a success
    - lines: impl Fn(&Value) -> Vec<String> - detail lines for a success
 * Output
    - Result<(), String>
*/
fn answer(
    args: &Args,
    command: &str,
    outcome: Outcome,
    summary: impl Fn(&Value) -> String,
    lines: impl Fn(&Value) -> Vec<String>,
) -> Result<(), String> {
    match outcome {
        Ok(result) => {
            let mut reasons = validate::strings(&result["reasons"]);
            let status = if reasons.iter().any(|code| code == "RESULT_SUPERSEDED") {
                Status::Blocked
            } else {
                Status::Ok
            };
            if reasons.is_empty() {
                reasons.push("OK".into());
            }
            let detail = lines(&result);
            let response = Response::new(command, status, summary(&result))
                .reasons(reasons)
                .data(result);
            finish(args, response, &detail)
        }
        Err(refusal) => refused(args, command, &refusal),
    }
}

/** Finish a refusal
 * Input
    - args: &Args - options
    - command: &str - command name
    - refusal: &Refusal - refusal
 * Output
    - Result<(), String>
*/
fn refused(args: &Args, command: &str, refusal: &Refusal) -> Result<(), String> {
    let approval = refusal.code == "APPROVAL_REQUIRED";
    let (status, decision) = if approval {
        (Status::ApprovalRequired, Decision::RequireApproval)
    } else {
        (Status::Denied, Decision::Deny)
    };
    let response = Response::new(
        command,
        status,
        format!("{}: {}", refusal.code, refusal.message),
    )
    .decision(decision)
    .reasons([refusal.code.clone()])
    .data(json!({"refusal": refusal}));
    let detail = if refusal.next.is_empty() {
        Vec::new()
    } else {
        vec![format!("Next: {}", refusal.next)]
    };
    finish(args, response, &detail)
}

/** The transport named by --broker (or CRANE_NETWORK_BROKER), else the local store
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options
 * Output
    - Box<dyn Transport>
*/
fn reach(workspace: &Workspace, args: &Args) -> Box<dyn Transport> {
    transport::choose(workspace, args.value("broker"))
}

/** Read-only operator view: a person locally, or a signed admin proof over the network
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options
    - op: &str - view
    - body: &Value - body
 * Output
    - Result<Outcome, String>
*/
fn view(workspace: &Workspace, args: &Args, op: &str, body: &Value) -> Result<Outcome, String> {
    let transport = reach(workspace, args);
    let auth = if args.value("broker").is_some()
        || std::env::var("CRANE_NETWORK_BROKER").is_ok_and(|url| !url.is_empty() && url != "local")
    {
        transport::admin_auth(workspace, op, body)?
    } else {
        Auth::Local
    };
    transport.call(op, &auth, body)
}

/** Run an operator view command
 * Input
    - args: &[String] - options
    - command: &str - command name
    - op: &str - view
    - body: Value - body
 * Output
    - Result<(), String>
*/
fn operator(args: &[String], command: &str, op: &str, body: Value) -> Result<(), String> {
    let args = parse(args, &["broker"], &[])?;
    let (workspace, _) = open()?;
    let outcome = view(&workspace, &args, op, &body)?;
    answer(
        &args,
        command,
        outcome,
        |result| match op {
            "agents" => format!(
                "{} node(s)",
                result["agents"].as_array().map_or(0, Vec::len)
            ),
            "dead_letters" => format!(
                "{} dead letter(s)",
                result["dead_letters"].as_array().map_or(0, Vec::len)
            ),
            _ => "done".into(),
        },
        |result| match op {
            "agents" => result["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(agent_line)
                .collect(),
            "dead_letters" => result["dead_letters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    format!(
                        "{} · {}",
                        api::message_line(item),
                        item["reason"].as_str().unwrap_or_default()
                    )
                })
                .collect(),
            _ => Vec::new(),
        },
    )
}

/** One line for a node in the agents view
 * Input
    - row: &Value - agent row
 * Output
    - String
*/
fn agent_line(row: &Value) -> String {
    let text = |key: &str| row[key].as_str().unwrap_or("-").to_string();
    let presence = if row["stale_heartbeat"] == json!(true) {
        "disconnected (stale heartbeat)".to_string()
    } else {
        text("presence")
    };
    format!(
        "{:<10} {:<9} {:<8} presence {:<30} operator {:<9} work {:<18} task {:<10} queue {}{}",
        text("id"),
        text("role"),
        text("provider"),
        presence,
        text("operator"),
        text("work"),
        text("current_task"),
        row["queue_depth"],
        if row["credential"] == json!(true) {
            ""
        } else {
            " · no credential"
        }
    )
}

/** 'crane network init --preset review': write the three-node review workflow as a draft
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn init(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "preset",
            "task",
            "tenant",
            "editor",
            "reviewer",
            "tester",
            "write",
            "suite",
            "revisions",
            "owner",
            "nodes",
            "provider",
            "laps",
        ],
        &["force"],
    )?;
    let (workspace, _) = open()?;
    let preset = args.value("preset").unwrap_or_default();
    if preset != "review" && !crate::network::shapes::SHAPES.contains(&preset.as_str()) {
        return Err(format!(
            "name the preset: --preset review (editor -> reviewer -> tester), or {} --nodes a,b,c",
            crate::network::shapes::SHAPES.join(", ")
        ));
    }
    if topology::draft(&workspace)?.is_some() && !args.flag("force") {
        return Err(format!(
            "a draft already exists in .crane/{}; pass --force to replace it",
            topology::DRAFT_FILE
        ));
    }
    if preset != "review" {
        return super::network_draft::init_shape(&workspace, &args);
    }
    let mut providers = std::collections::BTreeMap::new();
    for role in ["editor", "reviewer", "tester"] {
        let provider = args.value(role).unwrap_or_else(|| "local".into());
        if !model::PROVIDERS.contains(&provider.as_str()) {
            return Err(format!(
                "--{role} names provider '{provider}'; known: {}",
                model::PROVIDERS.join(", ")
            ));
        }
        providers.insert(role.to_string(), provider);
    }
    let preset = Preset {
        tenant_id: args.value("tenant").unwrap_or_else(|| "default".into()),
        repository_id: workspace.repository_id.clone(),
        task_id: args.value("task"),
        owner: args.value("owner").unwrap_or_else(actor),
        providers,
        write_scopes: args.value("write").map_or_else(
            || vec!["src/**".to_string()],
            |list| {
                list.split(',')
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect()
            },
        ),
        suite: args.value("suite").map_or_else(
            || vec!["npm test".to_string()],
            |list| {
                list.split(';')
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect()
            },
        ),
        max_revisions: args
            .value("revisions")
            .map(|value| {
                value
                    .parse::<u32>()
                    .map_err(|_| "--revisions takes a number")
            })
            .transpose()?
            .unwrap_or(2),
    };
    let draft = model::review_preset(&preset);
    topology::save_draft(&workspace, &draft)?;
    let findings = validate::validate(&draft, now_unix());
    let response = Response::new("network.init", Status::Ok, format!("draft written to .crane/{} (policy version {}); nothing is active until an admin approves it", topology::DRAFT_FILE, draft.policy_version()))
        .reasons(["DRAFT_WRITTEN"])
        .data(json!({"draft": draft, "policy_version": draft.policy_version(), "findings": findings}));
    finish(
        &args,
        response,
        &[
            "Next: crane network diff, then crane network approve --confirm VERSION --reason TEXT"
                .into(),
        ],
    )
}

/** 'crane network show': the active topology (or the draft)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn show(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &["draft"])?;
    let (workspace, state) = open()?;
    let (topology, label, version) = if args.flag("draft") {
        let draft = topology::draft(&workspace)?.ok_or("there is no draft")?;
        let version = draft.policy_version();
        (draft, "draft", version)
    } else {
        let Some(active) = topology::active(&state)? else {
            let response = Response::new(
                "network.show",
                Status::Ok,
                "this repository has not enabled the agent network",
            )
            .reasons(["NETWORK_NOT_ENABLED"])
            .data(json!({"enabled": false, "draft": topology::draft(&workspace)?.is_some()}));
            return finish(
                &args,
                response,
                &["Next: crane network init --preset review".into()],
            );
        };
        (active.topology, "active", active.policy_version)
    };
    let mut lines = vec!["Nodes:".to_string()];
    for node in &topology.nodes {
        lines.push(format!(
            "  {} ({}, {}) owner {} · operations {} · writes {} · commands {}",
            node.id,
            node.role,
            node.provider,
            node.owner,
            node.operations.join(", "),
            if node.write_scopes.is_empty() {
                "none".into()
            } else {
                node.write_scopes.join(", ")
            },
            if node.commands.is_empty() {
                "none".into()
            } else {
                node.commands.join("; ")
            }
        ));
    }
    lines.push("Edges:".into());
    for edge in &topology.edges {
        lines.push(format!(
            "  {} {} -> {}: {} · {}{}",
            edge.id,
            edge.from,
            edge.to,
            edge.kinds
                .iter()
                .map(|kind| kind.name())
                .collect::<Vec<_>>()
                .join(", "),
            edge.intent,
            edge.bound
                .as_ref()
                .map(|bound| format!(
                    " · loop at most {}x on {}, deadline {}s, exit {}",
                    bound.max_iterations, bound.counts_verdict, bound.deadline_seconds, bound.exit
                ))
                .unwrap_or_default()
        ));
    }
    for join in &topology.joins {
        lines.push(format!(
            "Gate {}: {} waits for {:?} {} from {}",
            join.id,
            join.node,
            join.mode,
            join.verdict,
            join.from.join(", ")
        ));
    }
    let response = Response::new("network.show", Status::Ok, format!("{label} topology {version}: {} nodes, {} edges", topology.nodes.len(), topology.edges.len()))
        .reasons(["OK"])
        .reference("policy_version", version.clone())
        .data(json!({"label": label, "policy_version": version, "topology": topology, "layout": topology::layout(&workspace)}));
    finish(&args, response, &lines)
}

/** Text of validation findings
 * Input
    - findings: &[validate::Finding] - findings
 * Output
    - Vec<String>
*/
fn finding_lines(findings: &[validate::Finding]) -> Vec<String> {
    findings
        .iter()
        .map(|finding| format!("{} {}: {}", finding.severity, finding.code, finding.message))
        .collect()
}

/** 'crane network validate': check the draft (default when one exists) or the active topology
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn validate_command(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &["draft", "active"])?;
    let (workspace, state) = open()?;
    let draft = topology::draft(&workspace)?;
    let (topology, label) = match (args.flag("active"), draft) {
        (false, Some(draft)) => (draft, "draft"),
        _ => (topology::active(&state)?.ok_or("there is no topology to validate; create a draft with 'crane network init --preset review'")?.topology, "active"),
    };
    let review = topology::review(&workspace, &state, &topology)?;
    let errors = review
        .findings
        .iter()
        .filter(|finding| finding.severity == "error")
        .count();
    let status = if errors == 0 {
        Status::Passed
    } else {
        Status::Failed
    };
    let codes = if review.findings.is_empty() {
        vec!["VALID".to_string()]
    } else {
        review
            .findings
            .iter()
            .map(|finding| finding.code.clone())
            .collect()
    };
    let response = Response::new("network.validate", status, format!("{label} topology {}: {errors} error(s), {} warning(s)", review.policy_version, review.findings.len() - errors))
        .reasons(codes)
        .reference("policy_version", review.policy_version.clone())
        .data(json!({"label": label, "policy_version": review.policy_version, "findings": review.findings, "valid": errors == 0}));
    finish(&args, response, &finding_lines(&review.findings))
}

/** 'crane network diff': the permissions diff an approver reviews, with the version to confirm
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn diff(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let (workspace, state) = open()?;
    let draft = topology::draft(&workspace)?.ok_or("there is no draft to compare")?;
    let review = topology::review(&workspace, &state, &draft)?;
    let mut lines = review.changes.clone();
    lines.extend(finding_lines(&review.findings));
    lines.push(format!("To activate: crane network approve --confirm {} --reason TEXT (an admin; this signs the topology)", review.policy_version));
    let response = Response::new("network.diff", Status::Ok, format!("{} permission change(s) in draft {}", review.changes.len(), review.policy_version))
        .reasons(["DIFF"])
        .reference("policy_version", review.policy_version.clone())
        .data(json!({"policy_version": review.policy_version, "changes": review.changes, "findings": review.findings}));
    finish(&args, response, &lines)
}

/** 'crane network simulate': decide a message against the topology without sending anything
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn simulate(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &["from", "to", "kind", "verdict", "grant", "write"],
        &["draft"],
    )?;
    let (workspace, state) = open()?;
    let topology = if args.flag("draft") {
        topology::draft(&workspace)?.ok_or("there is no draft")?
    } else {
        topology::active(&state)?
            .ok_or("the network is not active; simulate the draft with --draft")?
            .topology
    };
    let from = args.value("from").ok_or("--from NODE")?;
    let to = args.value("to").ok_or("--to NODE")?;
    let kind = Kind::parse(
        &args
            .value("kind")
            .unwrap_or_else(|| "inspection.request".into()),
    )?;
    let mut payload = json!({});
    if let Some(verdict) = args.value("verdict") {
        payload["verdict"] = json!(verdict);
    }
    let split = |value: Option<String>| {
        value
            .map(|list| {
                list.split(',')
                    .map(|item| item.trim().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    payload["grant"] = json!({"operations": split(args.value("grant")), "write_scopes": split(args.value("write"))});
    let decision = validate::authorize_send(&topology, &from, &to, kind, &payload, now_unix());
    let status = Status::of_decision(decision.decision);
    let mut lines = decision
        .reasons
        .iter()
        .map(|reason| format!("{}: {}", reason.code, reason.message))
        .collect::<Vec<_>>();
    if !decision.next.is_empty() {
        lines.push(format!("Next: {}", decision.next));
    }
    lines.push("Simulation only: nothing was sent or stored.".into());
    let response = Response::new(
        "network.simulate",
        status,
        format!(
            "{} {} -> {}: {}",
            kind.name(),
            from,
            to,
            crate::cli::protocol::name(&decision.decision)
        ),
    )
    .decision(decision.decision)
    .reasons(decision.reasons.iter().map(|reason| reason.code.clone()))
    .data(json!({"from": from, "to": to, "kind": kind, "decision": decision, "simulated": true}));
    finish(&args, response, &lines)
}

/** 'crane network approve': an admin activates the draft after confirming its policy version
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn approve(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["confirm", "reason"], &[])?;
    let (workspace, _) = open()?;
    let confirm = args
        .value("confirm")
        .ok_or("confirm the policy version 'crane network diff' shows: --confirm VERSION")?;
    let reason = args.value("reason").unwrap_or_default();
    match topology::approve(&workspace, &confirm, &reason) {
        Ok(active) => {
            let response = Response::new(
                "network.approve",
                Status::Ok,
                format!(
                    "topology {} is active (version {}), signed by {}",
                    active.policy_version, active.version, active.approved_by
                ),
            )
            .reasons(["TOPOLOGY_ACTIVATED"])
            .reference("policy_version", active.policy_version.clone())
            .data(json!({"active": active}));
            finish(
                &args,
                response,
                &["Next: issue node credentials with 'crane agent credential NODE'".into()],
            )
        }
        Err(error) => {
            let Some((code, message)) = error.split_once(": ").filter(|(code, _)| {
                code.chars()
                    .all(|character| character.is_ascii_uppercase() || character == '_')
            }) else {
                return Err(error);
            };
            refused(
                &args,
                "network.approve",
                &Refusal::new(
                    code,
                    message,
                    "fix the draft and run 'crane network diff' again",
                ),
            )
        }
    }
}

/** 'crane network disable': an admin removes the signed topology (rollback of activation)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn disable(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    let (workspace, _) = open()?;
    match topology::disable(&workspace, &args.value("reason").unwrap_or_default()) {
        Ok(version) => {
            let response = Response::new("network.disable", Status::Ok, format!("the agent network is disabled (version {version} removed); hooks and uploads behave as before it was enabled"))
                .reasons(["TOPOLOGY_DISABLED"])
                .data(json!({"disabled_version": version}));
            finish(&args, response, &[])
        }
        Err(error) => match error.split_once(": ").filter(|(code, _)| {
            code.chars()
                .all(|character| character.is_ascii_uppercase() || character == '_')
        }) {
            Some((code, message)) => {
                refused(&args, "network.disable", &Refusal::new(code, message, ""))
            }
            None => Err(error),
        },
    }
}

/** 'crane network layout': read or save node positions (never signed, never policy)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn layout(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["set"], &[])?;
    let (workspace, _) = open()?;
    if let Some(text) = args.value("set") {
        let value = serde_json::from_str::<Value>(&text)
            .map_err(|error| format!("--set is not JSON: {error}"))?;
        if let Err(error) = topology::save_layout(&workspace, &value) {
            let (code, message) = error.split_once(": ").unwrap_or(("LAYOUT_INVALID", &error));
            return refused(
                &args,
                "network.layout",
                &Refusal::new(
                    code,
                    message,
                    "send {\"nodes\": {\"ID\": {\"x\": N, \"y\": N}}}",
                ),
            );
        }
    }
    let response = Response::new(
        "network.layout",
        Status::Ok,
        format!(
            "layout of .crane/{} (unsigned; positions only)",
            topology::LAYOUT_FILE
        ),
    )
    .reasons(["OK"])
    .data(json!({"layout": topology::layout(&workspace)}));
    finish(&args, response, &[])
}

/** 'crane network broker': serve the transport
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn broker(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["listen", "port-file", "tls-cert", "tls-key"], &[])?;
    let (workspace, _) = open()?;
    let listen = args
        .value("listen")
        .unwrap_or_else(|| "127.0.0.1:7461".into());
    let port_file = args.value("port-file").map(std::path::PathBuf::from);
    let tls = match (args.value("tls-cert"), args.value("tls-key")) {
        (Some(certificate), Some(key)) => Some(transport::tls_config(
            std::path::Path::new(&certificate),
            std::path::Path::new(&key),
        )?),
        (None, None) => None,
        _ => return Err("pass both --tls-cert FILE and --tls-key FILE".into()),
    };
    transport::serve(&workspace, &listen, port_file.as_deref(), tls)
}

/** 'crane network capabilities': what each provider's adapter can actually do
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn capabilities(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let matrix = model::capability_matrix();
    let lines = matrix
        .iter()
        .map(|row| {
            format!(
        "{:<8} send {:<5} poll {:<9} resume {:<12} inspect {:<5} cancel {:<14} wake {:<5} tested {:<12} woken with {}",
        row.provider, row.send, row.poll, row.resume, row.inspect, row.cancel, row.wake, row.tested,
        if row.wake_with.is_empty() { "-" } else { row.wake_with }
    )
        })
        .collect::<Vec<_>>();
    let response = Response::new("network.capabilities", Status::Ok, "provider capabilities (tested: live = a real agent, hook_payload = the real hook path with recorded payloads, process = real separate processes)")
        .reasons(["OK"])
        .data(json!({"providers": matrix}));
    finish(&args, response, &lines)
}

/** 'crane message hold|release|drop|retry|redirect ID': a person controls one message's delivery
 * (admin proof; agents are refused by the CLI gate and by the broker)
 * Input
    - verb: &str - action
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
fn delivery(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason", "to", "broker"], &[])?;
    let (workspace, _) = open()?;
    let id = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane message {verb} ID --reason TEXT"))?;
    if verb == "redirect" && args.value("to").is_none() {
        return Err("crane message redirect ID --to NODE --reason TEXT".into());
    }
    let body = json!({"action": verb, "message": id, "reason": args.value("reason").unwrap_or_default(), "to": args.value("to")});
    let transport = reach(&workspace, &args);
    let auth = transport::admin_auth(&workspace, "delivery", &body)?;
    let outcome = transport.call("delivery", &auth, &body)?;
    answer(
        &args,
        &format!("message.{verb}"),
        outcome,
        |result| {
            format!(
                "{} is {}{}",
                result["message_id"].as_str().unwrap_or_default(),
                result["state"].as_str().unwrap_or_default(),
                result["to"]
                    .as_str()
                    .map(|to| format!(" (now addressed to {to})"))
                    .unwrap_or_default()
            )
        },
        |_| Vec::new(),
    )
}

/** 'crane message explain ID' and 'crane message held': where a message is, why, and what a person
 * can do next
 * Input
    - verb: &str - explain or held
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
fn delivery_view(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["broker"], &[])?;
    let (workspace, _) = open()?;
    if verb == "held" {
        let outcome = view(&workspace, &args, "held", &json!({}))?;
        return answer(
            &args,
            "message.held",
            outcome,
            |result| {
                format!(
                    "{} held message(s)",
                    result["held"].as_array().map_or(0, Vec::len)
                )
            },
            |result| {
                result["held"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|row| {
                        format!(
                            "{} {} {} -> {} on {}: {}\n    next: {}",
                            row["message_id"].as_str().unwrap_or_default(),
                            row["kind"].as_str().unwrap_or_default(),
                            row["from"].as_str().unwrap_or_default(),
                            row["to"].as_str().unwrap_or_default(),
                            row["edge"].as_str().unwrap_or("-"),
                            row["reason"].as_str().unwrap_or_default(),
                            validate::strings(&row["next"]).join(" | ")
                        )
                    })
                    .collect()
            },
        );
    }
    let id = args
        .positional
        .first()
        .cloned()
        .ok_or("crane message explain ID")?;
    let outcome = view(&workspace, &args, "message", &json!({"message": id}))?;
    answer(
        &args,
        "message.explain",
        outcome,
        |row| {
            format!(
                "{} {} {} -> {}: {} ({})",
                row["message_id"].as_str().unwrap_or_default(),
                row["kind"].as_str().unwrap_or_default(),
                row["from"].as_str().unwrap_or_default(),
                row["to"].as_str().unwrap_or_default(),
                row["state"].as_str().unwrap_or_default(),
                row["reason"].as_str().unwrap_or_default()
            )
        },
        |row| {
            let mut lines = vec![format!(
                "run {} · edge {} · attempts {}",
                row["run"].as_str().unwrap_or_default(),
                row["edge"].as_str().unwrap_or("-"),
                row["attempts"]
            )];
            lines.push("history:".into());
            for step in row["history"].as_array().into_iter().flatten() {
                lines.push(format!(
                    "  {} {} {}",
                    crate::platform::render::iso_time(step["at"].as_u64().unwrap_or(0)),
                    step["state"].as_str().unwrap_or_default(),
                    step["reason"].as_str().unwrap_or_default()
                ));
            }
            let next = validate::strings(&row["next"]);
            lines.push(if next.is_empty() {
                "next: nothing; it is finished".into()
            } else {
                format!("next: {}", next.join(" | "))
            });
            lines
        },
    )
}

/** 'crane network edges': every edge with its delivery mode, hold, and traffic
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn edges(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["broker"], &[])?;
    let (workspace, _) = open()?;
    let outcome = view(&workspace, &args, "edges", &json!({}))?;
    answer(
        &args,
        "network.edges",
        outcome,
        |result| format!("{} edge(s)", result["edges"].as_array().map_or(0, Vec::len)),
        |result| {
            result["edges"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| {
                    format!(
                        "{:<12} {} -> {}  delivery {}{}  carried {} · queued {} · held {}",
                        row["id"].as_str().unwrap_or_default(),
                        row["from"].as_str().unwrap_or_default(),
                        row["to"].as_str().unwrap_or_default(),
                        row["delivery"].as_str().unwrap_or("auto"),
                        if row["held"] == json!(true) {
                            format!(
                                " (held by an operator: {})",
                                row["hold_reason"].as_str().unwrap_or_default()
                            )
                        } else {
                            String::new()
                        },
                        row["carried"],
                        row["queued"],
                        row["waiting"]
                    )
                })
                .collect()
        },
    )
}

/** 'crane network edge hold|release EDGE --reason TEXT': hold new messages on an edge, or release
 * the edge and the messages it held
 * Input
    - verb: &str - hold or release
    - args: &[String] - arguments after the verb
 * Output
    - Result<(), String>
*/
fn edge_control(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason", "broker"], &[])?;
    let (workspace, _) = open()?;
    let edge = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane network edge {verb} EDGE --reason TEXT"))?;
    let body = json!({"action": format!("edge_{verb}"), "edge": edge, "reason": args.value("reason").unwrap_or_default()});
    let transport = reach(&workspace, &args);
    let auth = transport::admin_auth(&workspace, "delivery", &body)?;
    let outcome = transport.call("delivery", &auth, &body)?;
    answer(
        &args,
        &format!("network.edge.{verb}"),
        outcome,
        |result| {
            if result["held"] == json!(true) {
                format!("edge {edge} holds new messages until it is released")
            } else {
                format!(
                    "edge {edge} delivers again; released {} held message(s)",
                    result["released"].as_array().map_or(0, Vec::len)
                )
            }
        },
        |_| Vec::new(),
    )
}

/** 'crane network report': print the agent network section this machine's upload carries, exactly
 * as DataSea receives it (structure and state only; payloads, findings, artifacts, credentials and
 * code stay on the machine)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn report(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let view = crate::network::report::collect(&workspace);
    let lines = vec![serde_json::to_string_pretty(&view).map_err(|error| error.to_string())?];
    let response = Response::new(
        "network.report",
        Status::Ok,
        "the agent network section of this machine's upload (what DataSea shows)",
    )
    .reasons(["OK"])
    .data(view);
    finish(&args, response, &lines)
}

/** 'crane agent credential NODE': an admin issues a node credential and saves it on this machine
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn credential(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["out", "broker"], &["reinstate"])?;
    let (workspace, _) = open()?;
    let node = args
        .positional
        .first()
        .cloned()
        .ok_or("crane agent credential NODE")?;
    let body = json!({"node": node, "reinstate": args.flag("reinstate")});
    let auth = transport::admin_auth(&workspace, "credential", &body)?;
    let outcome = reach(&workspace, &args).call("credential", &auth, &body)?;
    let outcome = match outcome {
        Ok(mut result) => {
            let token = result["token"].as_str().unwrap_or_default().to_string();
            let path = args
                .value("out")
                .map(std::path::PathBuf::from)
                .map_or_else(|| transport::credential_path(&workspace, &node), Ok)?;
            transport::save_credential(&path, &token)?;
            // The credential is shown once, in the file only, never in the response
            result["token"] = json!("(saved)");
            result["saved_to"] = json!(path.display().to_string());
            Ok(result)
        }
        Err(refusal) => Err(refusal),
    };
    answer(
        &args,
        "agent.credential",
        outcome,
        |result| {
            format!(
                "credential for '{}' saved to {} (epoch {}); the previous one no longer works",
                result["node"].as_str().unwrap_or_default(),
                result["saved_to"].as_str().unwrap_or_default(),
                result["epoch"]
            )
        },
        |_| Vec::new(),
    )
}

/** 'crane agent pause|resume|drain|revoke|reroute NODE': administrative controls
 * Input
    - verb: &str - control
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn control(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason", "to", "broker"], &["yes"])?;
    let (workspace, _) = open()?;
    let node = args
        .positional
        .first()
        .cloned()
        .ok_or(format!("crane agent {verb} NODE --reason TEXT"))?;
    let mut body = json!({"action": verb, "node": node, "reason": args.value("reason").unwrap_or_default(), "to": args.value("to")});
    let transport = reach(&workspace, &args);
    if verb == "revoke" && !args.flag("yes") {
        // Revocation scope is confirmed: show what it reaches, change nothing
        body["dry_run"] = json!(true);
        let auth = transport::admin_auth(&workspace, "control", &body)?;
        let outcome = transport.call("control", &auth, &body)?;
        return match outcome {
            Ok(result) => {
                let scope = &result["scope"];
                let response = Response::new(
                    "agent.revoke",
                    Status::ApprovalRequired,
                    format!(
                        "revoking '{node}' reaches {}; nothing changed yet",
                        validate::strings(&scope["nodes"]).join(", ")
                    ),
                )
                .reasons(["REVOCATION_SCOPE"])
                .data(result.clone());
                finish(&args, response, &[
                    format!("{} queued to them, {} requests they sent, {} leases, {} effects in flight", scope["queued_to_them"], scope["requests_they_sent"], scope["leases"], scope["effects_in_flight"]),
                    format!("Confirm with: crane agent revoke {node} --reason TEXT --yes"),
                ])
            }
            Err(refusal) => refused(&args, "agent.revoke", &refusal),
        };
    }
    let auth = transport::admin_auth(&workspace, "control", &body)?;
    let outcome = transport.call("control", &auth, &body)?;
    answer(
        &args,
        &format!("agent.{verb}"),
        outcome,
        |result| match verb {
            "revoke" => format!(
                "revoked {}",
                validate::strings(&result["revoked"]).join(", ")
            ),
            "reroute" => format!(
                "moved {} request(s) from '{}' to '{}'",
                result["moved"].as_array().map_or(0, Vec::len),
                node,
                result["to"].as_str().unwrap_or_default()
            ),
            _ => format!(
                "'{node}' is {}",
                result["operator"].as_str().unwrap_or_default()
            ),
        },
        |result| {
            result["skipped"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    format!(
                        "skipped {}: {}",
                        item["message_id"].as_str().unwrap_or_default(),
                        item["reason"].as_str().unwrap_or_default()
                    )
                })
                .collect()
        },
    )
}

/** 'crane agent wrap NODE -- PROGRAM': run a coding agent behind its node's wrapper; the program's
 * hooks see the node binding, the wrapper reports presence until the program exits
 * Input
    - args: &[String] - options, then '--' and the program
 * Output
    - Result<(), String>
*/
fn wrap(args: &[String]) -> Result<(), String> {
    let split = args
        .iter()
        .position(|arg| arg == "--")
        .ok_or("crane agent wrap NODE -- PROGRAM [ARGS...]")?;
    let options = parse(&args[..split], WRAP_KEYS, &["wake"])?;
    let program = args.get(split + 1..).unwrap_or_default().to_vec();
    if program.is_empty() {
        return Err("name the program to run after '--'".into());
    }
    wrapped(&options, program, None)
}

/** Options 'crane agent wrap' and 'crane agent run' share */
const WRAP_KEYS: &[&str] = &["broker", "poll", "max-wakes", "cooldown"];

/** 'crane agent run NODE [--model M] [--prompt TEXT] [--wake ...]': start a node's coding agent
 * through its provider's adapter (the provider's own headless CLI), behind the node's wrapper; the
 * usage the CLI reports is recorded for model recommendations
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn run_node(args: &[String]) -> Result<(), String> {
    let keys = [WRAP_KEYS, &["model", "prompt"]].concat();
    let options = parse(args, &keys, &["wake", "print"])?;
    let node = options
        .positional
        .first()
        .cloned()
        .ok_or("crane agent run NODE [--model M] [--prompt TEXT] [--wake]")?;
    let (workspace, state) = open()?;
    let active =
        topology::active(&state)?.ok_or("the agent network is not active in this repository")?;
    let policy = active
        .topology
        .node(&node)
        .cloned()
        .ok_or(format!("'{node}' is not a node of the active topology"))?;
    let settings = adapter::load(&workspace)?;
    let saved = settings.nodes.get(&node).cloned().unwrap_or_default();
    let model = options.value("model").or(saved.model.clone());
    let prompt = options.value("prompt").unwrap_or_else(|| {
        adapter::prompt(&policy, &active.topology, saved.instructions.as_deref())
    });
    let program = adapter::command(&policy.provider, model.as_deref(), &prompt, &saved.args)?;
    if options.flag("print") {
        let response = Response::new(
            "agent.run",
            Status::Ok,
            format!(
                "'{node}' would start {} ({})",
                policy.provider,
                model.as_deref().unwrap_or("its CLI's default model")
            ),
        )
        .reasons(["OK"])
        .data(
            json!({"node": node, "provider": policy.provider, "model": model, "command": program}),
        );
        return finish(&options, response, &[program.join(" ")]);
    }
    wrapped(&options, program, Some((policy.provider.clone(), model)))
}

/** One wrapper: the node, its broker, and what it starts
 * Fields
    - node: String - node
    - first: String - program name
    - reach: Box<dyn Transport> - broker transport
    - auth: Auth - node credential
    - instance: String - wrapper instance id
    - wake: bool - wake mode
    - adapter: Option<(String, Option<String>)> - provider and model when an adapter started it
*/
struct Wrapping {
    node: String,
    first: String,
    reach: Box<dyn Transport>,
    auth: Auth,
    instance: String,
    wake: bool,
    adapter: Option<(String, Option<String>)>,
}

impl Wrapping {
    /** Report presence, and what is running
     * Input
        - connected: bool - the wrapper is up
        - running: Option<u64> - when the current program started, if one runs
     * Output
        - Result<Outcome, String>
    */
    fn beat(&self, connected: bool, running: Option<u64>) -> Result<Outcome, String> {
        let label = match &self.adapter {
            Some((provider, model)) => format!(
                "{provider} ({})",
                model.as_deref().unwrap_or("default model")
            ),
            None => self.first.clone(),
        };
        self.reach.call(
            "heartbeat",
            &self.auth,
            &json!({"instance": self.instance, "connected": connected, "wake": self.wake,
                "running": running.map(|_| label), "running_since": running}),
        )
    }

    /** Run the program once: heartbeats while it runs, its output passed through (and read for
     * usage when an adapter started it), and the session recorded with what it used
     * Input
        - command: Command - the program
     * Output
        - Result<std::process::ExitStatus, String>
    */
    fn run_once(&self, mut command: Command) -> Result<std::process::ExitStatus, String> {
        let started = crate::platform::now_millis();
        let _ = self.beat(true, Some(started));
        let capture = self.adapter.is_some();
        if capture {
            // A provider CLI started by an adapter is headless: its prompt is an argument, so it
            // gets no input (claude otherwise waits 3 seconds for some)
            command.stdin(std::process::Stdio::null());
            command.stdout(std::process::Stdio::piped());
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start {}: {error}", self.first))?;
        let reader = child.stdout.take().map(|mut out| {
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let mut seen = Vec::new();
                let mut chunk = [0u8; 8192];
                while let Ok(read) = out.read(&mut chunk) {
                    if read == 0 {
                        break;
                    }
                    let _ = std::io::stdout().write_all(&chunk[..read]);
                    if seen.len() < 4 * 1024 * 1024 {
                        seen.extend_from_slice(&chunk[..read]);
                    }
                }
                String::from_utf8_lossy(&seen).into_owned()
            })
        });
        let mut last_beat = crate::platform::now_millis();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
                break status;
            }
            std::thread::sleep(Duration::from_millis(500));
            if crate::platform::now_millis().saturating_sub(last_beat) >= 20_000 {
                let _ = self.beat(true, Some(started));
                last_beat = crate::platform::now_millis();
            }
        };
        let output = reader
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let ended = crate::platform::now_millis();
        let (provider, model) = self.adapter.clone().unwrap_or_default();
        let used = adapter::usage(&provider, &output);
        let _ = self.reach.call(
            "usage",
            &self.auth,
            &json!({"model": model, "started_at": started, "ended_at": ended, "exit_code": status.code(),
                "input_tokens": used.input_tokens, "output_tokens": used.output_tokens, "cost_usd": used.cost_usd,
                "source": if self.adapter.is_some() { used.source } else { "none".into() }}),
        );
        let _ = self.beat(true, None);
        Ok(status)
    }
}

/** Run a program behind a node's wrapper, once or in wake mode
 * Input
    - options: &Args - wrapper options
    - program: Vec<String> - the program and its arguments
    - adapter: Option<(String, Option<String>)> - provider and model when an adapter built it
 * Output
    - Result<(), String>
*/
fn wrapped(
    options: &Args,
    program: Vec<String>,
    adapter: Option<(String, Option<String>)>,
) -> Result<(), String> {
    let node = options
        .positional
        .first()
        .cloned()
        .ok_or("crane agent wrap NODE -- PROGRAM")?;
    let first = program[0].clone();
    let (workspace, state) = open()?;
    let active =
        topology::active(&state)?.ok_or("the agent network is not active in this repository")?;
    let policy = active
        .topology
        .node(&node)
        .cloned()
        .ok_or(format!("'{node}' is not a node of the active topology"))?;
    let token_file = transport::credential_path(&workspace, &node)?;
    let wrapping = Wrapping {
        node: node.clone(),
        first: first.clone(),
        reach: transport::choose(&workspace, options.value("broker")),
        auth: transport::node_auth(&workspace, &node)?,
        instance: format!(
            "wrap-{}-{}",
            std::process::id(),
            crate::platform::now_millis()
        ),
        wake: options.flag("wake"),
        adapter,
    };
    if let Err(refusal) = wrapping.beat(true, None)? {
        return Err(api::refusal_text(&refusal));
    }
    eprintln!(
        "crane: '{node}' ({}, {}) is wrapped; its hooks enforce the node's signed policy ({}).",
        policy.role, policy.provider, active.policy_version
    );
    let command = || {
        let mut command = Command::new(&first);
        command
            .args(&program[1..])
            .env("CRANE_NETWORK_NODE", &node)
            .env("CRANE_NETWORK_TOKEN_FILE", &token_file);
        if let Some(broker) = options.value("broker") {
            command.env("CRANE_NETWORK_BROKER", broker);
        }
        command
    };
    if wrapping.wake {
        let seconds = |key: &str, default: u64| -> Result<u64, String> {
            options.value(key).map_or(Ok(default), |value| {
                value
                    .parse::<u64>()
                    .map_err(|_| format!("--{key} takes a whole number, not '{value}'"))
            })
        };
        let settings = WakeSettings {
            poll: seconds("poll", 5)?.max(1),
            cooldown: seconds("cooldown", 30)?,
            max_wakes: options
                .value("max-wakes")
                .map(|value| {
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("--max-wakes takes a whole number, not '{value}'"))
                })
                .transpose()?,
        };
        let outcome = wake_loop(&wrapping, &command, &settings);
        let _ = wrapping.beat(false, None);
        return outcome;
    }
    let status = wrapping.run_once(command());
    let _ = wrapping.beat(false, None);
    exit_of(&first, status?)
}

/** How a wake-mode wrapper watches its node
 * Fields
    - poll: u64 - seconds between queue checks
    - cooldown: u64 - seconds to wait after a run before starting another
    - max_wakes: Option<u64> - stop after this many runs (None: run until stopped)
*/
struct WakeSettings {
    poll: u64,
    cooldown: u64,
    max_wakes: Option<u64>,
}

/** Keep a node's wrapper connected and start its program whenever messages wait for it; a paused,
 * draining or revoked node is never woken, and a refused check (a revoked credential, a
 * disabled network) ends the loop
 * Input
    - wrapping: &Wrapping - the wrapper
    - command: &dyn Fn() -> Command - builds the program's command
    - settings: &WakeSettings - poll, cooldown and limit
 * Output
    - Result<(), String> - after max_wakes runs, the last run's exit (Ok on 0, else its exit code);
      an error when a check is refused or the program cannot start
*/
fn wake_loop(
    wrapping: &Wrapping,
    command: &dyn Fn() -> Command,
    settings: &WakeSettings,
) -> Result<(), String> {
    let (node, first) = (&wrapping.node, &wrapping.first);
    eprintln!(
        "crane: waiting for work for '{node}'; {first} starts when a message is queued (every {}s check).",
        settings.poll
    );
    let mut wakes = 0u64;
    let mut last_run_end: Option<u64> = None;
    let mut last_status: Option<std::process::ExitStatus> = None;
    let mut last_beat = crate::platform::now_millis();
    loop {
        if settings.max_wakes.is_some_and(|limit| wakes >= limit) {
            eprintln!("crane: '{node}' was woken {wakes} time(s); the wrapper stops.");
            return last_status.map_or(Ok(()), |status| exit_of(first, status));
        }
        let row = match wrapping.reach.call("status", &wrapping.auth, &json!({}))? {
            Ok(row) => row,
            Err(refusal) => return Err(api::refusal_text(&refusal)),
        };
        let operator = row["operator"].as_str().unwrap_or("enabled");
        let pending = row["pending"].as_u64().unwrap_or(0);
        let cooled = last_run_end.is_none_or(|end| {
            crate::platform::now_millis().saturating_sub(end) >= settings.cooldown * 1000
        });
        if operator == "revoked" || operator == "expired" {
            return Err(format!(
                "{}3:'{node}' is {operator}; the wrapper stops",
                super::protocol::EXIT_PREFIX
            ));
        }
        if pending > 0 && operator == "enabled" && cooled {
            wakes += 1;
            eprintln!(
                "crane: {pending} message(s) wait for '{node}'; starting {first} (wake {wakes})."
            );
            let mut next = command();
            next.env("CRANE_NETWORK_WAKE", format!("{pending} pending"));
            let status = wrapping.run_once(next)?;
            last_beat = crate::platform::now_millis();
            last_run_end = Some(last_beat);
            last_status = Some(status);
            if !status.success() {
                eprintln!(
                    "crane: {first} exited with {:?}; the messages stay queued.",
                    status.code()
                );
            }
            continue;
        }
        std::thread::sleep(Duration::from_secs(settings.poll));
        if crate::platform::now_millis().saturating_sub(last_beat) >= 20_000 {
            if let Err(refusal) = wrapping.beat(true, None)? {
                return Err(api::refusal_text(&refusal));
            }
            last_beat = crate::platform::now_millis();
        }
    }
}

/** 'crane agent switch NODE --model M|--default [--provider P] --reason TEXT': change the model a
 * node's adapter starts (unsigned, effective at its next start) and, with --provider, its provider
 * (a draft change an admin approves, since the node's hooks and capabilities depend on it)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn switch(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["model", "provider", "reason"], &["default"])?;
    let (workspace, state) = open()?;
    let node = args
        .positional
        .first()
        .cloned()
        .ok_or("crane agent switch NODE --model M [--provider P] --reason TEXT")?;
    let reason = args.value("reason").unwrap_or_default();
    if reason.trim().is_empty() {
        return refused(
            &args,
            "agent.switch",
            &Refusal::new(
                "REASON_REQUIRED",
                "a switch is recorded with why it was made",
                "give --reason TEXT",
            ),
        );
    }
    let active = topology::active(&state)?.map(|active| active.topology);
    let mut draft = topology::draft(&workspace)?.or_else(|| active.clone());
    let current = draft
        .as_ref()
        .and_then(|topology| topology.node(&node).cloned())
        .or_else(|| {
            active
                .as_ref()
                .and_then(|topology| topology.node(&node).cloned())
        })
        .ok_or(format!(
            "'{node}' is not a node of the draft or the active topology"
        ))?;
    let provider = args
        .value("provider")
        .unwrap_or_else(|| current.provider.clone());
    if !model::PROVIDERS.contains(&provider.as_str()) {
        return Err(format!(
            "--provider '{provider}'; known: {}",
            model::PROVIDERS.join(", ")
        ));
    }
    let mut lines = Vec::new();
    let mut settings = adapter::load(&workspace)?;
    let wanted = if args.flag("default") {
        Some(None)
    } else {
        args.value("model").map(Some)
    };
    if let Some(Some(name)) = &wanted {
        let book = crate::flow::model::FlowBook::of(&state)?;
        let listed = book
            .models
            .iter()
            .filter(|entry| entry.provider == provider)
            .collect::<Vec<_>>();
        if listed.is_empty() {
            lines.push(format!("note: the organization lists no {provider} models ('crane flow models add --provider {provider} --model {name} --tag light|frontier|strong'), so recommendations cannot rank this one"));
        } else if !listed
            .iter()
            .any(|entry| &entry.model == name && entry.available)
        {
            let available = listed
                .iter()
                .filter(|entry| entry.available)
                .map(|entry| entry.model.clone())
                .collect::<Vec<_>>()
                .join(", ");
            return refused(
                &args,
                "agent.switch",
                &Refusal::new("MODEL_NOT_AVAILABLE", format!("'{name}' is not an available {provider} model of the organization; available: {available}"), "pick a listed model, or list it with 'crane flow models add'"),
            );
        }
    }
    let provider_changes = provider != current.provider;
    let model_change = match (&wanted, provider_changes) {
        (Some(model), _) => Some(model.clone()),
        (None, true) => Some(None),
        (None, false) => None,
    };
    if let Some(model) = model_change {
        let before = adapter::switch(
            &mut settings,
            &node,
            model.clone(),
            &actor(),
            &reason,
            crate::platform::now_millis(),
        );
        adapter::save(&workspace, &settings)?;
        lines.push(format!(
            "model: {} -> {} (from its next start; nothing to sign)",
            before.as_deref().unwrap_or("CLI default"),
            model.as_deref().unwrap_or("CLI default")
        ));
    }
    if provider_changes {
        let topology = draft.as_mut().expect("the node was found");
        if let Some(entry) = topology.nodes.iter_mut().find(|entry| entry.id == node) {
            entry.provider = provider.clone();
        }
        topology::save_draft(&workspace, topology)?;
        lines.push(format!(
            "provider: {} -> {provider} in the draft; it takes effect when an admin approves it ('crane network diff', then 'crane network approve --confirm {} --reason TEXT')",
            current.provider,
            topology.policy_version()
        ));
    }
    if lines.is_empty() {
        return Err("name what to switch: --model M, --default, or --provider P".into());
    }
    let response = Response::new("agent.switch", Status::Ok, format!("switched '{node}'"))
        .reasons([if provider_changes { "PROVIDER_DRAFTED" } else { "MODEL_SWITCHED" }])
        .data(json!({"node": node, "provider": provider, "model": settings.nodes.get(&node).and_then(|entry| entry.model.clone()), "needs_approval": provider_changes}));
    finish(&args, response, &lines)
}

/** 'crane agent adapters': each provider's adapter, and the provider and model of every node
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn adapters_view(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let (workspace, state) = open()?;
    let settings = adapter::load(&workspace)?;
    let topology = topology::active(&state)?
        .map(|active| active.topology)
        .or(topology::draft(&workspace)?);
    let nodes = topology
        .map(|topology| {
            topology
                .nodes
                .iter()
                .map(|node| {
                    let saved = settings.nodes.get(&node.id).cloned().unwrap_or_default();
                    json!({"node": node.id, "provider": node.provider, "model": saved.model, "switches": saved.switches})
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut lines = adapter::adapters()
        .iter()
        .map(|item| {
            format!(
                "{:<8} {}  usage: {}{}",
                item.provider,
                item.form,
                item.usage,
                if item.verified {
                    ""
                } else {
                    " (not checked against the real CLI)"
                }
            )
        })
        .collect::<Vec<_>>();
    for node in &nodes {
        lines.push(format!(
            "node {:<10} {} · {}",
            node["node"].as_str().unwrap_or_default(),
            node["provider"].as_str().unwrap_or_default(),
            node["model"].as_str().unwrap_or("CLI default model")
        ));
    }
    let response = Response::new(
        "agent.adapters",
        Status::Ok,
        format!(
            "{} adapter(s), {} node(s)",
            adapter::adapters().len(),
            nodes.len()
        ),
    )
    .reasons(["OK"])
    .data(json!({"adapters": adapter::adapters(), "nodes": nodes}));
    finish(&args, response, &lines)
}

/** 'crane agent usage [NODE]': the sessions adapters recorded, with what each used
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn usage_view(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["broker"], &[])?;
    let (workspace, _) = open()?;
    let node = args.positional.first().cloned();
    let outcome = view(&workspace, &args, "sessions", &json!({"node": node}))?;
    answer(
        &args,
        "agent.usage",
        outcome,
        |result| {
            format!(
                "{} session(s)",
                result["sessions"].as_array().map_or(0, Vec::len)
            )
        },
        |result| {
            result["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| {
                    let number = |key: &str| {
                        row[key]
                            .as_u64()
                            .map_or("unknown".to_string(), |value| value.to_string())
                    };
                    format!(
                        "{} {:<10} {} {:<22} {}s · in {} · out {} · cost {} · exit {} · runs {}",
                        row["id"].as_str().unwrap_or_default(),
                        row["node"].as_str().unwrap_or_default(),
                        row["provider"].as_str().unwrap_or_default(),
                        row["model"].as_str().unwrap_or("default model"),
                        (row["ended_at"]
                            .as_u64()
                            .unwrap_or(0)
                            .saturating_sub(row["started_at"].as_u64().unwrap_or(0)))
                            / 1000,
                        number("input_tokens"),
                        number("output_tokens"),
                        row["cost_usd"]
                            .as_f64()
                            .map_or("unknown".to_string(), |cost| format!("${cost:.4}")),
                        row["exit_code"],
                        validate::strings(&row["runs"]).join(",")
                    )
                })
                .collect()
        },
    )
}

/** The model recommendations of every node (or one), computed from the broker's outcomes and
 * sessions, the organization's models, the adapter settings, and any token prices
 * Input
    - workspace: &Workspace - repository
    - args: &Args - options (broker)
    - only: Option<&str> - one node
 * Output
    - Result<Vec<Value>, String>
*/
pub(crate) fn recommendations(
    workspace: &Workspace,
    args: &Args,
    only: Option<&str>,
) -> Result<Vec<Value>, String> {
    let state = State::load(workspace)?;
    let active =
        topology::active(&state)?.ok_or("the agent network is not active in this repository")?;
    let quality = view(workspace, args, "quality", &json!({}))?
        .map_err(|refusal| api::refusal_text(&refusal))?;
    let sessions = view(workspace, args, "sessions", &json!({}))?
        .map_err(|refusal| api::refusal_text(&refusal))?;
    let book = crate::flow::model::FlowBook::of(&state)?;
    Ok(crate::network::recommend::recommend(
        &active.topology,
        &quality,
        sessions["sessions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
        &book,
        &adapter::load(workspace)?,
        &crate::network::recommend::prices(workspace),
        only,
    ))
}

/** 'crane agent recommend [NODE]': the model each node should use, why, and what it would save;
 * nothing changes until a person runs the 'apply' command
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn recommend_view(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["broker"], &[])?;
    let (workspace, _) = open()?;
    let only = args.positional.first().cloned();
    let rows = recommendations(&workspace, &args, only.as_deref())?;
    let mut lines = Vec::new();
    for row in &rows {
        let current = row["current"]["model"].as_str().unwrap_or("CLI default");
        let target = row["recommended"]["model"].as_str();
        lines.push(format!(
            "{} ({}, {}): {}{} [confidence {}]",
            row["node"].as_str().unwrap_or_default(),
            row["provider"].as_str().unwrap_or_default(),
            current,
            row["action"].as_str().unwrap_or_default().replace('_', " "),
            target
                .map(|model| format!(" -> {model}"))
                .unwrap_or_default(),
            row["confidence"].as_str().unwrap_or_default()
        ));
        for why in validate::strings(&row["why"]) {
            lines.push(format!("    why: {why}"));
        }
        let estimate = &row["estimate"];
        if !estimate.is_null() {
            let money = |key: &str| {
                estimate[key]
                    .as_f64()
                    .map_or("unknown".to_string(), |value| format!("${value:.4}"))
            };
            lines.push(format!(
                "    per session: now {} · recommended {} · saving {}{}",
                money("cost_per_session_now"),
                money("cost_per_session_recommended"),
                money("saving_per_session_usd"),
                estimate["seconds_saved_per_session"]
                    .as_f64()
                    .map(|seconds| format!(" · {seconds:.0}s faster"))
                    .unwrap_or_default()
            ));
            lines.push(format!(
                "    note: {}",
                estimate["note"].as_str().unwrap_or_default()
            ));
        }
        if let Some(apply) = row["apply"].as_str() {
            lines.push(format!("    apply: {apply}"));
        }
    }
    let changes = rows
        .iter()
        .filter(|row| row["recommended"].is_object())
        .count();
    let response = Response::new(
        "agent.recommend",
        Status::Ok,
        format!("{changes} of {} node(s) have a model recommendation; nothing changes until a person applies one", rows.len()),
    )
    .reasons(["OK"])
    .data(json!({"recommendations": rows}));
    finish(&args, response, &lines)
}

/** 'crane message usage --as NODE ...': a wrapped program reports what its session used (for
 * programs no adapter reads)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn usage_report(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "as",
            "model",
            "input-tokens",
            "output-tokens",
            "cost-usd",
            "duration-ms",
            "exit-code",
            "broker",
        ],
        &[],
    )?;
    let (workspace, _) = open()?;
    let node = args.value("as").ok_or("crane message usage --as NODE [--model M] [--input-tokens N] [--output-tokens N] [--cost-usd X] [--duration-ms N]")?;
    let whole = |key: &str| -> Result<Option<u64>, String> {
        args.value(key)
            .map(|value| {
                value
                    .parse::<u64>()
                    .map_err(|_| format!("--{key} takes a whole number"))
            })
            .transpose()
    };
    let now = crate::platform::now_millis();
    let duration = whole("duration-ms")?.unwrap_or(0);
    let cost = args
        .value("cost-usd")
        .map(|value| {
            value
                .parse::<f64>()
                .map_err(|_| "--cost-usd takes a number".to_string())
        })
        .transpose()?;
    let exit = args
        .value("exit-code")
        .map(|value| {
            value
                .parse::<i64>()
                .map_err(|_| "--exit-code takes a number".to_string())
        })
        .transpose()?;
    let body = json!({"model": args.value("model"), "started_at": now.saturating_sub(duration), "ended_at": now,
        "input_tokens": whole("input-tokens")?, "output_tokens": whole("output-tokens")?, "cost_usd": cost, "exit_code": exit, "source": "reported"});
    let auth = transport::node_auth(&workspace, &node)?;
    let outcome = reach(&workspace, &args).call("usage", &auth, &body)?;
    answer(
        &args,
        "message.usage",
        outcome,
        |result| {
            format!(
                "recorded session {} for '{node}'",
                result["session"]["id"].as_str().unwrap_or_default()
            )
        },
        |_| Vec::new(),
    )
}

/** Turn a wrapped program's exit status into the command's result
 * Input
    - first: &str - program name
    - status: std::process::ExitStatus - its exit status
 * Output
    - Result<(), String> - Ok on 0, else an error carrying the same exit code
*/
fn exit_of(first: &str, status: std::process::ExitStatus) -> Result<(), String> {
    match status.code() {
        Some(0) => Ok(()),
        Some(code) => Err(format!(
            "{}{code}:{first} exited with {code}",
            super::protocol::EXIT_PREFIX
        )),
        None => Err(format!("{first} was stopped")),
    }
}

/** Run 'crane message ...'
 * Input
    - args: &[String] - arguments after 'message'
 * Output
    - Result<(), String>
*/
pub(crate) fn message(args: &[String]) -> Result<(), String> {
    let verb = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or_default();
    match verb {
        "hold" | "release" | "drop" | "retry" | "redirect" => return delivery(verb, rest),
        "explain" | "held" => return delivery_view(verb, rest),
        "usage" => return usage_report(rest),
        _ => {}
    }
    let keys = [api::SEND_KEYS, api::REPLY_KEYS, &["happened", "reference"]].concat();
    let args = parse(rest, &keys, &["disconnect"])?;
    let (workspace, _) = open()?;
    let node = args
        .value("as")
        .ok_or("name the node you act as: --as NODE (its credential must be on this machine)")?;
    let first = || {
        args.positional
            .first()
            .cloned()
            .ok_or(format!("crane message {verb} needs an id"))
    };
    let (op, body) = match verb {
        "send" => ("send", api::send_body(&workspace, &args)?),
        "ack" => ("ack", json!({"message_id": first()?})),
        "accept" => ("accept", json!({"message_id": first()?})),
        "reply" => ("reply", api::reply_body(&first()?, &args)?),
        "artifact" => ("artifact", json!({"reference": first()?})),
        "context" => ("context", json!({"message_id": first()?})),
        "heartbeat" => (
            "heartbeat",
            json!({"instance": "cli", "connected": !args.flag("disconnect")}),
        ),
        "status" => ("status", json!({})),
        "effect" => {
            let action = args
                .positional
                .get(1)
                .cloned()
                .ok_or("crane message effect ID begin|done|reconcile KEY")?;
            let key = args
                .positional
                .get(2)
                .cloned()
                .ok_or("crane message effect ID begin|done|reconcile KEY")?;
            (
                "effect",
                json!({"message_id": first()?, "action": action, "key": key, "lease": args.value("lease").and_then(|lease| lease.parse::<u64>().ok()), "happened": args.value("happened"), "evidence": args.value("evidence")}),
            )
        }
        _ => return Err(USAGE.into()),
    };
    let auth = transport::node_auth(&workspace, &node)?;
    let outcome = reach(&workspace, &args).call(op, &auth, &body)?;
    let command = format!("message.{verb}");
    answer(
        &args,
        &command,
        outcome,
        |result| {
            crate::network::hook::render(op, result)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string()
        },
        |result| {
            crate::network::hook::render(op, result)
                .lines()
                .skip(1)
                .map(str::to_string)
                .collect()
        },
    )
}

/** Run 'crane inbox': a node's own inbox (--as NODE, delivering), or the operator view of one
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
pub(crate) fn inbox(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["as", "wait", "broker"], &["all"])?;
    let (workspace, _) = open()?;
    if let Some(node) = args.value("as") {
        let auth = transport::node_auth(&workspace, &node)?;
        let wait = args
            .value("wait")
            .map(|value| value.parse::<u64>().map_err(|_| "--wait takes seconds"))
            .transpose()?
            .unwrap_or(0);
        let body = json!({"all": args.flag("all"), "wait_ms": wait * 1000});
        let transport = reach(&workspace, &args);
        let outcome = transport::wait_inbox(transport.as_ref(), &auth, &body, wait * 1000)?;
        let via = transport.describe();
        return answer(
            &args,
            "inbox",
            outcome,
            |result| {
                format!(
                    "{}: {} open, {} newly delivered (via {via})",
                    node,
                    result["open"].as_array().map_or(0, Vec::len),
                    result["delivered"].as_array().map_or(0, Vec::len)
                )
            },
            api::inbox_lines,
        );
    }
    let node = args
        .positional
        .first()
        .cloned()
        .ok_or("crane inbox --as NODE (your own) or crane inbox NODE (operator view)")?;
    let body = json!({"node": node, "all": args.flag("all")});
    let outcome = view(&workspace, &args, "inbox_of", &body)?;
    answer(
        &args,
        "inbox.view",
        outcome,
        |result| {
            format!(
                "{node}: {} open (operator view; nothing was delivered)",
                result["open"].as_array().map_or(0, Vec::len)
            )
        },
        |result| {
            result["open"]
                .as_array()
                .into_iter()
                .flatten()
                .map(api::message_line)
                .collect()
        },
    )
}

/** One line about a live snapshot
 * Input
    - snapshot: &Value - the broker's live view
 * Output
    - String
*/
fn live_summary(snapshot: &Value) -> String {
    let runs = snapshot["runs"].as_array().map_or(&[][..], Vec::as_slice);
    let running = runs.iter().filter(|run| run["state"] == "RUNNING").count();
    format!(
        "{running} run(s) running, {} shown, {} message(s) held · as of {}",
        runs.len(),
        snapshot["held"],
        crate::platform::render::iso_time(snapshot["at"].as_u64().unwrap_or(0))
    )
}

/** Seconds since a time, for display
 * Input
    - now: u64 - Unix milliseconds
    - then: &Value - Unix milliseconds, or null
 * Output
    - String
*/
fn ago(now: u64, then: &Value) -> String {
    then.as_u64().map_or("-".into(), |then| {
        format!("{}s", now.saturating_sub(then) / 1000)
    })
}

/** The lines of a live snapshot: each run, where it is and what waits; then the nodes
 * Input
    - snapshot: &Value - the broker's live view
 * Output
    - Vec<String>
*/
fn live_lines(snapshot: &Value) -> Vec<String> {
    let now = snapshot["at"].as_u64().unwrap_or(0);
    let mut lines = Vec::new();
    for run in snapshot["runs"].as_array().into_iter().flatten() {
        let at = validate::strings(&run["at"]);
        lines.push(format!(
            "{} task {} {} · at {} · hops {}/{} · {} elapsed",
            run["id"].as_str().unwrap_or_default(),
            run["task_id"].as_str().unwrap_or_default(),
            run["state"].as_str().unwrap_or_default(),
            if at.is_empty() {
                "-".into()
            } else {
                at.join(", ")
            },
            run["hops_used"],
            run["max_hops"],
            ago(now, &run["started_at"])
        ));
        for active in run["active"].as_array().into_iter().flatten() {
            lines.push(format!(
                "  working: {} on {} {} from {} for {}{}",
                active["node"].as_str().unwrap_or("-"),
                active["kind"].as_str().unwrap_or_default(),
                active["message_id"].as_str().unwrap_or_default(),
                active["from"].as_str().unwrap_or_default(),
                ago(now, &active["since"]),
                active["text"]
                    .as_str()
                    .map(|text| format!(" · {text}"))
                    .unwrap_or_default()
            ));
        }
        for waiting in run["waiting"].as_array().into_iter().flatten() {
            lines.push(format!(
                "  waiting: {} {} {} → {} for {}{}",
                waiting["state"].as_str().unwrap_or_default(),
                waiting["kind"].as_str().unwrap_or_default(),
                waiting["message_id"].as_str().unwrap_or_default(),
                waiting["to"].as_str().unwrap_or_default(),
                ago(now, &waiting["since"]),
                waiting["text"]
                    .as_str()
                    .map(|text| format!(" · {text}"))
                    .unwrap_or_default()
            ));
        }
    }
    for node in snapshot["nodes"].as_array().into_iter().flatten() {
        lines.push(format!(
            "node {} ({}) {} · working {} · queued {} · held {}{}",
            node["id"].as_str().unwrap_or_default(),
            node["provider"].as_str().unwrap_or_default(),
            node["presence"].as_str().unwrap_or_default(),
            node["working"],
            node["queued"],
            node["held"],
            node["running"]
                .as_str()
                .map(|running| format!(
                    " · running {running} for {}",
                    ago(now, &node["running_since"])
                ))
                .unwrap_or_default()
        ));
    }
    for edge in snapshot["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|edge| edge["held"] == json!(true) || edge["in_flight"].as_u64() > Some(0))
    {
        lines.push(format!(
            "edge {} {} → {} · {} in flight{}",
            edge["id"].as_str().unwrap_or_default(),
            edge["from"].as_str().unwrap_or_default(),
            edge["to"].as_str().unwrap_or_default(),
            edge["in_flight"],
            if edge["held"] == json!(true) {
                " · HELD"
            } else {
                ""
            }
        ));
    }
    lines
}

/** Run 'crane run list|inspect|pause|resume|cancel'
 * Input
    - args: &[String] - arguments after 'run'
 * Output
    - Result<(), String>
*/
pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let verb = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or_default();
    let args = parse(
        rest,
        &["node", "reason", "broker", "interval", "times"],
        &[],
    )?;
    let (workspace, _) = open()?;
    match verb {
        "live" => {
            let body = json!({"detail": true, "run": args.positional.first()});
            let outcome = view(&workspace, &args, "live", &body)?;
            answer(&args, "run.live", outcome, live_summary, live_lines)
        }
        "watch" => {
            let interval = args
                .value("interval")
                .map_or(Ok(2), |value| value.parse::<u64>())
                .map_err(|_| "--interval takes whole seconds")?
                .max(1);
            let times = args
                .value("times")
                .map(|value| value.parse::<u64>())
                .transpose()
                .map_err(|_| "--times takes a count")?;
            let body = json!({"detail": true, "run": args.positional.first()});
            let mut shown = 0;
            loop {
                let snapshot = view(&workspace, &args, "live", &body)?
                    .map_err(|refusal| api::refusal_text(&refusal))?;
                print!("\x1b[2J\x1b[H");
                println!(
                    "{} (every {interval}s; Ctrl+C stops)",
                    live_summary(&snapshot)
                );
                for line in live_lines(&snapshot) {
                    println!("{line}");
                }
                shown += 1;
                if times.is_some_and(|times| shown >= times) {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_secs(interval));
            }
        }
        "list" => {
            let outcome = view(&workspace, &args, "runs", &json!({}))?;
            answer(
                &args,
                "run.list",
                outcome,
                |result| format!("{} run(s)", result["runs"].as_array().map_or(0, Vec::len)),
                |result| {
                    result["runs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|run| {
                            format!(
                                "{} task {} {} · hops {}/{} · {} messages, {} open · revision {}",
                                run["id"].as_str().unwrap_or_default(),
                                run["task_id"].as_str().unwrap_or_default(),
                                run["state"].as_str().unwrap_or_default(),
                                run["hops_used"],
                                run["max_hops"],
                                run["messages"],
                                run["open"],
                                run["revision"].as_str().unwrap_or("-")
                            )
                        })
                        .collect()
                },
            )
        }
        "inspect" => {
            let id = args
                .positional
                .first()
                .cloned()
                .ok_or("crane run inspect RUN")?;
            let outcome = view(
                &workspace,
                &args,
                "run",
                &json!({"run": id, "node": args.value("node")}),
            )?;
            answer(
                &args,
                "run.inspect",
                outcome,
                |result| {
                    format!(
                        "{} is {}",
                        id,
                        result["run"]["state"].as_str().unwrap_or_default()
                    )
                },
                api::run_lines,
            )
        }
        "pause" | "resume" | "cancel" => {
            let id = args
                .positional
                .first()
                .cloned()
                .ok_or(format!("crane run {verb} RUN --reason TEXT"))?;
            let body = json!({"action": verb, "run": id, "reason": args.value("reason").unwrap_or_default()});
            let auth = transport::admin_auth(&workspace, "run_control", &body)?;
            let outcome = reach(&workspace, &args).call("run_control", &auth, &body)?;
            answer(
                &args,
                &format!("run.{verb}"),
                outcome,
                |result| {
                    format!("{} is {} (was {}); {} open message(s) cancelled, {} result(s) kept as evidence", id, result["state"].as_str().unwrap_or_default(), result["previous"].as_str().unwrap_or_default(), result["cancelled"].as_array().map_or(0, Vec::len), result["evidence_kept"])
                },
                |_| Vec::new(),
            )
        }
        _ => Err(USAGE.into()),
    }
}
