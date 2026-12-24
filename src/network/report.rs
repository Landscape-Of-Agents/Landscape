// What a machine uploads to DataSea about its agent network: structure and state only. The topology
// (nodes, edges, joins, fleets, limits), the unsigned layout, each node's presence and operator
// state, run summaries, the ordered handoff (who sent which kind to whom, state, verdict, revision,
// short digests), and recent decisions with their reason codes. Payloads, findings, questions,
// artifacts, credentials, and code never leave the machine; explanations pass the secret screen.
// It also carries a live snapshot taken at upload time (where each run was, what waited, which edges
// were held; no message text and no wrapper command lines), each node's adapter model and session
// totals (tokens, cost, time), and the model recommendations. DataSea shows it as of generated_at:
// it is only as fresh as the last upload.

use serde_json::{json, Value};

use super::broker;
use super::model::CONTRACT;
use super::topology;
use crate::governance::state::State;
use crate::governance::workspace::Workspace;

/** Redact and cap text before it leaves the machine
 * Input
    - text: &str - text
 * Output
    - String
*/
fn shared(text: &str) -> String {
    let (clean, _) = crate::telemetry::redact::redact(text);
    clean.chars().take(400).collect()
}

/** Collect the network report of a repository
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value {contract, enabled, ...}; {contract, enabled: false} when the repository has not
      enabled the network and has no draft
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let state = match State::load(workspace) {
        Ok(state) => state,
        Err(error) => {
            return json!({"contract": CONTRACT, "enabled": false, "error": shared(&error)})
        }
    };
    let active = topology::active(&state).ok().flatten();
    let draft = topology::draft(workspace).ok().flatten();
    if active.is_none() && draft.is_none() {
        return json!({"contract": CONTRACT, "enabled": false});
    }
    let now = crate::platform::now_millis();
    let store = broker::directory(workspace)
        .and_then(|dir| broker::read_store(&dir))
        .unwrap_or_default();
    let mut report = json!({
        "contract": CONTRACT, "enabled": active.is_some(),
        "layout": topology::layout(workspace),
        "capabilities": super::model::capability_matrix(),
    });
    if let Some(draft) = &draft {
        let review = topology::review(workspace, &state, draft).ok();
        report["draft"] = json!({
            "policy_version": draft.policy_version(), "topology": draft,
            "findings": review.as_ref().map(|review| &review.findings), "changes": review.as_ref().map(|review| &review.changes),
            "pending": active.as_ref().is_none_or(|active| &active.topology != draft),
        });
    }
    let Some(active) = active else {
        return report;
    };
    let topology = &active.topology;
    report["policy_version"] = json!(active.policy_version);
    report["version"] = json!(active.version);
    report["approved_at"] = json!(active.approved_at);
    report["topology"] = json!(topology);
    let mut agents = broker::agents(&store, topology, now);
    if let Some(rows) = agents["agents"].as_array_mut() {
        for row in rows {
            if let Some(object) = row.as_object_mut() {
                object.remove("wrapper");
                object.remove("lease");
            }
            if let Some(reason) = row["operator_reason"].as_str().map(shared) {
                row["operator_reason"] = json!(reason);
            }
        }
    }
    report["agents"] = agents["agents"].clone();
    let runs = store.runs.values().rev().take(20).map(|run| {
        let handoff = store.ordered().into_iter().filter(|stored| stored.message.correlation_id == run.id).map(|stored| json!({
            "message_id": stored.message.message_id, "from": stored.message.from, "to": stored.message.to,
            "kind": stored.message.kind, "state": stored.delivery.state, "work": stored.delivery.work,
            "verdict": stored.message.payload["verdict"], "revision": stored.message.subject.revision,
            "digest": stored.message.subject.digest.as_deref().map(|digest| digest.chars().take(16).collect::<String>()),
            "attempts": stored.delivery.attempts, "reason": stored.delivery.reason.as_deref().map(shared),
            "sent_at": stored.message.sent_at, "system": stored.delivery.system,
        })).collect::<Vec<_>>();
        let view = broker::run_view(&store, topology, &run.id, None).unwrap_or(Value::Null);
        json!({
            "id": run.id, "task_id": run.task_id, "state": run.state, "reason": run.reason.as_deref().map(shared),
            "hops_used": run.hops_used, "max_hops": topology.limits.max_hops, "revision": run.revision,
            "started_at": run.started_at, "deadline_at": run.deadline_at, "handoff": handoff,
            "gates": view["gates"], "loops": view["loops"],
            "decisions": store.decisions.iter().filter(|decision| decision.run.as_deref() == Some(run.id.as_str())).map(|decision| json!({
                "id": decision.id, "at": decision.at, "node": decision.node, "operation": decision.operation,
                "decision": decision.decision, "execution": decision.execution, "assessment": decision.assessment,
                "reasons": decision.reasons, "explanation": shared(&decision.explanation),
            })).collect::<Vec<_>>(),
        })
    }).collect::<Vec<_>>();
    report["runs"] = json!(runs);
    report["inbox"] = json!(store.ordered().into_iter().filter(|stored| stored.delivery.state.is_open()).map(|stored| json!({
        "message_id": stored.message.message_id, "to": stored.message.to, "from": stored.message.from,
        "kind": stored.message.kind, "state": stored.delivery.state, "run": stored.message.correlation_id,
        "task_id": stored.message.task_id, "sent_at": stored.message.sent_at,
        "expires_at": stored.message.sent_at + stored.message.ttl_seconds * 1000, "attempts": stored.delivery.attempts,
    })).collect::<Vec<_>>());
    report["dead_letters"] = json!(store.ordered().into_iter().filter(|stored| matches!(stored.delivery.state, broker::DeliveryState::DeadLettered | broker::DeliveryState::Expired)).map(|stored| json!({
        "message_id": stored.message.message_id, "to": stored.message.to, "from": stored.message.from,
        "kind": stored.message.kind, "state": stored.delivery.state, "reason": stored.delivery.reason.as_deref().map(shared),
    })).collect::<Vec<_>>());
    report["chain_ok"] = json!(store.verify_chain().is_ok());
    report["generated_at"] = json!(now);
    let mut live = broker::live(&store, topology, false, now);
    if let Some(nodes) = live["nodes"].as_array_mut() {
        for node in nodes {
            node["running"] = json!(node["running"].is_string());
        }
    }
    report["live"] = live;
    let settings = super::adapter::load(workspace).unwrap_or_default();
    report["usage"] = usage(&store, topology, &settings);
    let sessions = store
        .sessions
        .iter()
        .filter_map(|session| serde_json::to_value(session).ok())
        .collect::<Vec<_>>();
    let book = crate::flow::model::FlowBook::of(&state).unwrap_or_default();
    let mut recommendations = super::recommend::recommend(
        topology,
        &broker::quality(&store, topology),
        &sessions,
        &book,
        &settings,
        &super::recommend::prices(workspace),
        None,
    );
    for row in &mut recommendations {
        row["why"] = json!(crate::network::validate::strings(&row["why"])
            .iter()
            .map(|line| shared(line))
            .collect::<Vec<_>>());
    }
    report["recommendations"] = json!(recommendations);
    report
}

/** Per node: the model its adapter uses and its session totals; no prompts, no output
 * Input
    - store: &broker::Store - store
    - topology: &super::model::Topology - topology
    - settings: &super::adapter::Settings - adapter settings
 * Output
    - Value [{node, provider, model, sessions, input_tokens, output_tokens, cost_usd, seconds, last_at}]
*/
fn usage(
    store: &broker::Store,
    topology: &super::model::Topology,
    settings: &super::adapter::Settings,
) -> Value {
    json!(topology.nodes.iter().map(|node| {
        let sessions = store.sessions.iter().filter(|session| session.node == node.id).collect::<Vec<_>>();
        let sum = |pick: &dyn Fn(&broker::Session) -> Option<u64>| sessions.iter().filter_map(|session| pick(session)).sum::<u64>();
        let costs = sessions.iter().filter_map(|session| session.cost_usd).collect::<Vec<_>>();
        json!({
            "node": node.id, "provider": node.provider,
            "model": settings.nodes.get(&node.id).and_then(|adapter| adapter.model.clone()),
            "sessions": sessions.len(),
            "input_tokens": sum(&|session| session.input_tokens), "output_tokens": sum(&|session| session.output_tokens),
            "cost_usd": if costs.is_empty() { Value::Null } else { json!(costs.iter().sum::<f64>()) },
            "seconds": sessions.iter().map(|session| session.ended_at.saturating_sub(session.started_at) / 1000).sum::<u64>(),
            "last_at": sessions.iter().map(|session| session.started_at).max(),
        })
    }).collect::<Vec<_>>())
}
