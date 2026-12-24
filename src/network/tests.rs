use super::*;

use std::collections::BTreeMap;

use serde_json::json;

use crate::telemetry::model::Decision;
use model::{
    capabilities, capability_matrix, review_preset, Activation, Edge, Join, JoinMode, Kind, Preset,
    Topology,
};
use validate::{authorize_send, diff, validate, Finding};

/** A fixed time (Unix seconds) so expiry checks are deterministic */
const NOW: u64 = 1_800_000_000;

/** The review preset used by every test: editor, reviewer, tester
 * Input
    - None
 * Output
    - Topology
*/
fn preset() -> Topology {
    review_preset(&Preset {
        tenant_id: "demo".into(),
        repository_id: "repo".into(),
        task_id: Some("MER-184".into()),
        owner: "owner@example.test".into(),
        providers: BTreeMap::new(),
        write_scopes: vec!["src/ui/**".into()],
        suite: vec!["npm test".into()],
        max_revisions: 2,
    })
}

/** The error codes of a validation, in order
 * Input
    - findings: &[Finding] - findings
 * Output
    - Vec<String>
*/
fn errors(findings: &[Finding]) -> Vec<String> {
    findings
        .iter()
        .filter(|finding| finding.severity == "error")
        .map(|finding| finding.code.clone())
        .collect()
}

/** The first finding with a code
 * Input
    - findings: &[Finding] - findings
    - code: &str - code
 * Output
    - Finding (panics when absent)
*/
fn finding(findings: &[Finding], code: &str) -> Finding {
    findings
        .iter()
        .find(|finding| finding.code == code)
        .cloned()
        .unwrap_or_else(|| panic!("no {code} in {findings:?}"))
}

/** A plain edge
 * Input
    - id: &str - edge id
    - from: &str - sender
    - to: &str - recipient
    - kinds: Vec<Kind> - kinds
 * Output
    - Edge
*/
fn edge(id: &str, from: &str, to: &str, kinds: Vec<Kind>) -> Edge {
    Edge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        intent: "test".into(),
        kinds,
        condition: None,
        prerequisite: false,
        bound: None,
        delivery: model::DeliveryMode::Auto,
    }
}

/** The preset validates: its two cycles are each closed by a bounded edge
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_review_preset_is_valid_and_its_cycles_are_bounded() {
    let topology = preset();
    let findings = validate(&topology, NOW);
    assert!(errors(&findings).is_empty(), "{findings:?}");
    let bounded = topology
        .edges
        .iter()
        .filter(|edge| edge.bound.is_some())
        .map(|edge| edge.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(bounded, ["e-revise", "e-report"]);
    assert!(topology.policy_version().starts_with("net-"));
    assert_eq!(
        topology.policy_version(),
        preset().policy_version(),
        "the version is deterministic"
    );
}

/** Removing a loop bound reports the exact cycle
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn an_unbounded_cycle_names_its_path() {
    let mut topology = preset();
    topology
        .edges
        .iter_mut()
        .find(|edge| edge.id == "e-revise")
        .unwrap()
        .bound = None;
    let findings = validate(&topology, NOW);
    let unbounded = finding(&findings, "LOOP_UNBOUNDED");
    assert_eq!(unbounded.path, ["editor", "reviewer", "editor"]);
}

/** A cycle of prerequisites can never start, and is reported apart from a communication loop
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_circular_prerequisite_is_a_dependency_cycle() {
    let mut topology = preset();
    for edge in &mut topology.edges {
        if edge.id == "e-inspect" || edge.id == "e-revise" {
            edge.prerequisite = true;
        }
    }
    let findings = validate(&topology, NOW);
    let cycle = finding(&findings, "DEPENDENCY_CYCLE");
    assert_eq!(cycle.path.first(), cycle.path.last());
    assert!(
        cycle.path.contains(&"editor".to_string()) && cycle.path.contains(&"reviewer".to_string()),
        "{cycle:?}"
    );
}

/** A child holds a subset of its parent's delegable authority, and delegation cannot circle
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn delegation_is_a_subset_and_acyclic() {
    let mut topology = preset();
    let editor = topology.node("editor").unwrap().clone();
    let mut helper = editor.clone();
    helper.id = "helper".into();
    helper.parent = Some("editor".into());
    helper.operations = vec!["checkout.write".into()];
    helper.write_scopes = vec!["src/server/**".into()];
    topology.nodes.push(helper);
    let codes = errors(&validate(&topology, NOW));
    assert_eq!(
        codes
            .iter()
            .filter(|code| *code == "DELEGATION_EXCEEDS_PARENT")
            .count(),
        2,
        "{codes:?}"
    );
    // Within the ceiling and the parent's scopes, the same child is accepted
    let mut topology = preset();
    topology
        .nodes
        .iter_mut()
        .find(|node| node.id == "editor")
        .unwrap()
        .delegation_ceiling = vec!["checkout.write".into()];
    let mut helper = editor.clone();
    helper.id = "helper".into();
    helper.parent = Some("editor".into());
    helper.operations = vec!["checkout.write".into()];
    helper.write_scopes = vec!["src/ui/cards/**".into()];
    helper.subscribes = Vec::new();
    topology.nodes.push(helper);
    assert!(!errors(&validate(&topology, NOW)).contains(&"DELEGATION_EXCEEDS_PARENT".to_string()));
    // A parent chain that circles back
    topology
        .nodes
        .iter_mut()
        .find(|node| node.id == "editor")
        .unwrap()
        .parent = Some("helper".into());
    assert_eq!(
        finding(&validate(&topology, NOW), "PARENT_CYCLE")
            .path
            .len(),
        3
    );
}

/** No node is given an administrative operation, and roles keep their separation
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn admin_operations_and_role_conflicts_are_rejected() {
    let mut topology = preset();
    topology
        .nodes
        .iter_mut()
        .find(|node| node.id == "editor")
        .unwrap()
        .operations
        .push("policy.sign".into());
    topology
        .nodes
        .iter_mut()
        .find(|node| node.id == "reviewer")
        .unwrap()
        .operations
        .push("checkout.write".into());
    let codes = errors(&validate(&topology, NOW));
    assert!(codes.contains(&"ADMIN_OPERATION".to_string()), "{codes:?}");
    assert!(codes.contains(&"ROLE_CONFLICT".to_string()), "{codes:?}");
}

/** A quorum larger than the eligible senders can never be met
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn an_impossible_quorum_is_unsatisfiable() {
    let mut topology = preset();
    topology.joins = vec![Join {
        id: "j".into(),
        node: "tester".into(),
        mode: JoinMode::Quorum,
        from: vec!["reviewer".into()],
        quorum: Some(2),
        verdict: "pass".into(),
    }];
    assert!(errors(&validate(&topology, NOW)).contains(&"JOIN_UNSATISFIABLE".to_string()));
}

/** Waking a hooked provider warns that it needs a wake-mode wrapper; it is not an error
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn wake_on_a_hooked_provider_is_a_warning() {
    let mut topology = preset();
    let reviewer = topology
        .nodes
        .iter_mut()
        .find(|node| node.id == "reviewer")
        .unwrap();
    reviewer.provider = "claude".into();
    reviewer.activation = Activation::Wake;
    let findings = validate(&topology, NOW);
    assert_eq!(finding(&findings, "WAKE_NEEDS_WRAPPER").severity, "warning");
    assert!(findings
        .iter()
        .all(|finding| finding.code != "WAKE_UNSUPPORTED"));
    assert!(errors(&findings).is_empty());
}

/** An edge permits only its declared kinds, in its direction, to a node that can act on them
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn sends_follow_edges_and_operations() {
    let topology = preset();
    let allowed = authorize_send(
        &topology,
        "editor",
        "reviewer",
        Kind::InspectionRequest,
        &json!({}),
        NOW,
    );
    assert_eq!(allowed.decision, Decision::Allow);
    assert_eq!(allowed.edge.as_deref(), Some("e-inspect"));
    let refused = |from: &str, to: &str, kind: Kind| {
        let decision = authorize_send(&topology, from, to, kind, &json!({}), NOW);
        assert_eq!(decision.decision, Decision::Deny, "{from} -> {to} {kind:?}");
        decision.reasons.last().unwrap().code.clone()
    };
    // The reviewer may not ask for work, whatever edge exists
    assert_eq!(
        refused("reviewer", "tester", Kind::WorkRequest),
        "OPERATION_NOT_ALLOWED"
    );
    // The tester may report, but there is no edge to the reviewer
    assert_eq!(refused("tester", "reviewer", Kind::Completion), "NO_EDGE");
    assert_eq!(refused("ghost", "reviewer", Kind::Context), "UNKNOWN_NODE");
    // An added edge does not give the recipient an operation it lacks
    let mut widened = topology.clone();
    widened
        .edges
        .push(edge("e-x", "editor", "reviewer", vec![Kind::WorkRequest]));
    let decision = authorize_send(
        &widened,
        "editor",
        "reviewer",
        Kind::WorkRequest,
        &json!({}),
        NOW,
    );
    assert_eq!(decision.decision, Decision::Deny);
}

/** The diff shows each change with a sign, and nothing for an identical topology
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn diff_lists_additions_removals_and_changes() {
    let before = preset();
    assert!(diff(Some(&before), &before).is_empty());
    let mut after = before.clone();
    after.nodes.retain(|node| node.id != "tester");
    after
        .edges
        .retain(|edge| edge.to != "tester" && edge.from != "tester");
    after.joins.clear();
    after
        .nodes
        .iter_mut()
        .find(|node| node.id == "editor")
        .unwrap()
        .write_scopes
        .push("docs".into());
    let lines = diff(Some(&before), &after);
    assert!(
        lines.iter().any(|line| line.starts_with("- node tester")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("+ editor write scopes: docs")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"- join j-reviewed on tester".to_string()),
        "{lines:?}"
    );
    // A first activation only adds (and states the run limits)
    let first = diff(None, &before);
    assert!(
        first
            .iter()
            .all(|line| line.starts_with('+') || line.starts_with("~ run limits")),
        "{first:?}"
    );
    assert!(
        first
            .iter()
            .any(|line| line.starts_with("+ join j-reviewed")),
        "{first:?}"
    );
}

/** Every kind round-trips through its wire name, and requests map to their own operation
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn kinds_round_trip_and_map_to_operations() {
    for name in [
        "inspection.request",
        "inspection.result",
        "work.request",
        "completion",
        "failure",
        "context",
    ] {
        assert_eq!(Kind::parse(name).unwrap().name(), name);
    }
    assert!(Kind::parse("grant.authority")
        .unwrap_err()
        .starts_with("UNKNOWN_KIND: "));
    assert_eq!(Kind::InspectionRequest.operation(), "inspection.request");
    assert_eq!(Kind::Completion.operation(), "work.report");
    assert!(Kind::InspectionRequest.is_request() && Kind::InspectionResult.is_result());
}

/** The capability matrix covers every provider; known ones are woken by a wake-mode wrapper
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn capabilities_are_declared_per_provider() {
    let matrix = capability_matrix();
    assert_eq!(matrix.len(), model::PROVIDERS.len());
    for provider in ["claude", "codex", "copilot", "gemini"] {
        let row = capabilities(provider);
        assert!(row.wake && row.wake_with.ends_with("PROMPT"), "{provider}");
        assert_eq!(
            row.tested, "hook_payload",
            "{provider}: no live session is claimed"
        );
    }
    assert!(!capabilities("acme").wake);
}

/** The decision log is a hash chain: editing any record breaks verification
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_decision_log_detects_tampering() {
    let mut store = broker::Store::default();
    for (index, decision) in [Decision::Allow, Decision::Deny, Decision::RequireApproval]
        .into_iter()
        .enumerate()
    {
        store.decide(broker::record(
            "editor",
            "message.send",
            decision,
            vec![format!("C{index}")],
            "why".into(),
            "net-1",
            NOW + index as u64,
        ));
    }
    assert!(store.verify_chain().is_ok());
    assert_eq!(store.decisions[1].previous, store.decisions[0].digest);
    let mut edited = store.clone();
    edited.decisions[1].decision = Decision::Allow;
    assert!(edited.verify_chain().unwrap_err().contains("d-2"));
    let mut dropped = store.clone();
    dropped.decisions.remove(1);
    assert!(dropped.verify_chain().unwrap_err().contains("d-3"));
}

/** Presence is unknown for a node never seen, and disconnected once its contact is stale
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn presence_follows_contact() {
    let mut store = broker::Store::default();
    assert_eq!(broker::presence(&store, "reviewer", NOW), "unknown");
    store
        .nodes
        .entry("reviewer".into())
        .or_default()
        .last_contact = Some(NOW);
    assert_ne!(
        broker::presence(&store, "reviewer", NOW + 1_000),
        "disconnected"
    );
    assert_eq!(
        broker::presence(&store, "reviewer", NOW + 10 * 60 * 1000),
        "disconnected"
    );
}

/** Options for a shape of three nodes
 * Input
    - nodes: &[&str] - node ids
 * Output
    - shapes::ShapeOptions
*/
fn shape_options(nodes: &[&str]) -> shapes::ShapeOptions {
    shapes::ShapeOptions {
        tenant_id: "demo".into(),
        repository_id: "repo".into(),
        task_id: Some("MER-200".into()),
        owner: "owner@example.test".into(),
        nodes: nodes.iter().map(|node| node.to_string()).collect(),
        provider: "claude".into(),
        write_scopes: vec!["src/**".into()],
        laps: 2,
    }
}

#[test]
fn pipeline_ring_and_fanout_shapes_validate_and_finish_at_the_right_node() {
    let pipeline = shapes::build("pipeline", &shape_options(&["plan", "build", "check"])).unwrap();
    assert_eq!(errors(&validate(&pipeline, 0)), Vec::<String>::new());
    assert_eq!(pipeline.completes_on, vec!["check".to_string()]);
    let ring = shapes::build("ring", &shape_options(&["a", "b", "c"])).unwrap();
    assert_eq!(errors(&validate(&ring, 0)), Vec::<String>::new());
    let closing = ring
        .edges
        .iter()
        .find(|edge| edge.from == "c" && edge.to == "a")
        .expect("the ring closes");
    let bound = closing.bound.as_ref().expect("the closing edge is bounded");
    assert_eq!(
        (bound.max_iterations, bound.counts_verdict.as_str()),
        (2, "*")
    );
    let fanout = shapes::build("fanout", &shape_options(&["lead", "w1", "w2", "collect"])).unwrap();
    assert_eq!(errors(&validate(&fanout, 0)), Vec::<String>::new());
    assert_eq!(fanout.completes_on, vec!["collect".to_string()]);
    assert!(fanout
        .joins
        .iter()
        .any(|join| join.node == "collect" && join.from.len() == 2));
    assert!(shapes::build("star", &shape_options(&["a", "b"])).is_err());
}

#[test]
fn a_star_bound_counts_every_message_and_a_verdict_bound_only_its_verdict() {
    let every = shapes::bound(3, "*");
    assert!(every.counts("pass") && every.counts("changes_requested"));
    let one = shapes::bound(2, "changes_requested");
    assert!(one.counts("changes_requested") && !one.counts("pass"));
}

#[test]
fn completes_on_must_name_nodes_and_edits_keep_old_digests() {
    let mut topology = preset();
    let before = topology.policy_version();
    let text = serde_json::to_string(&topology).unwrap();
    assert!(
        !text.contains("completes_on") && !text.contains("\"delivery\""),
        "the review preset serializes as before: {text}"
    );
    topology.completes_on = vec!["nobody".into()];
    assert!(errors(&validate(&topology, 0)).contains(&"UNKNOWN_NODE".to_string()));
    topology.completes_on.clear();
    assert_eq!(topology.policy_version(), before);
    topology.edges[0].delivery = model::DeliveryMode::Hold;
    assert_ne!(
        topology.policy_version(),
        before,
        "holding an edge is a policy change an admin approves"
    );
}

#[test]
fn adapters_build_each_providers_command_and_read_its_usage() {
    assert_eq!(
        adapter::command("claude", Some("claude-sonnet-5-5"), "go", &[]).unwrap(),
        [
            "claude",
            "-p",
            "go",
            "--output-format",
            "json",
            "--model",
            "claude-sonnet-5-5"
        ]
    );
    assert_eq!(
        adapter::command("codex", Some("gpt-x"), "go", &[]).unwrap(),
        ["codex", "exec", "--json", "-m", "gpt-x", "go"]
    );
    assert_eq!(
        adapter::command("gemini", None, "go", &[]).unwrap(),
        ["gemini", "-p", "go", "--output-format", "json"]
    );
    assert!(adapter::command("local", None, "go", &[]).is_err());
    let claude = adapter::usage(
        "claude",
        r#"{"type":"result","total_cost_usd":0.25,"usage":{"input_tokens":100,"cache_read_input_tokens":900,"output_tokens":50}}"#,
    );
    assert_eq!(
        (claude.input_tokens, claude.output_tokens, claude.cost_usd),
        (Some(1000), Some(50), Some(0.25))
    );
    let codex = adapter::usage("codex", "{\"type\":\"turn.started\"}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":3}}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}\n");
    assert_eq!(
        (codex.input_tokens, codex.output_tokens, codex.cost_usd),
        (Some(15), Some(5), None)
    );
    let gemini = adapter::usage(
        "gemini",
        r#"{"response":"ok","stats":{"models":{"gemini-x":{"tokens":{"prompt":40,"candidates":7}}}}}"#,
    );
    assert_eq!(
        (gemini.input_tokens, gemini.output_tokens),
        (Some(40), Some(7))
    );
    assert_eq!(adapter::usage("claude", "not json").source, "none");
    assert_eq!(adapter::usage("copilot", "{}").source, "none");
}
