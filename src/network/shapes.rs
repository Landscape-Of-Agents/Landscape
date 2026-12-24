// Graph shapes beyond the review preset, and the draft edits a person (or the VS Code node editor)
// makes one node, edge, or join at a time. Every shape is an ordinary topology: the same validation
// decides it, and every cycle is closed by a bounded edge.
//
//   pipeline  a -> b -> c: each node hands work to the next; results go back one hop
//   ring      a -> b -> c -> a: a circular list; the closing edge counts every message ("*") and
//             stops the run after the given number of laps
//   fanout    lead -> each worker; a gate holds the collector until every worker passed, then the
//             lead hands the combined work to the collector
//   blank     no nodes: start from nothing and add them
//
// A run finishes when a node of completes_on returns a passing completion: the last stage of a
// pipeline, the collector of a fan-out, and the first member of a ring (when the work comes back to
// it and it is satisfied). Other nodes' passes only answer their own request.
//
// Results travel back on their own edge, bounded by failures (like the review preset's report edge),
// so a request and its result never form an unbounded cycle.

use super::model::{
    Activation, Budgets, DeliveryMode, Edge, Join, JoinMode, Kind, LoopBound, Node, RunLimits,
    Topology, TOPOLOGY_FORMAT,
};

/** The shapes 'crane network init --preset' knows besides review */
pub(crate) const SHAPES: &[&str] = &["pipeline", "ring", "fanout", "blank"];

/** Options shared by every shape
 * Fields
    - tenant_id: String - tenant
    - repository_id: String - repository
    - task_id: Option<String> - task
    - owner: String - owner of every node
    - nodes: Vec<String> - node ids in order (for fanout: lead, workers..., collector)
    - provider: String - provider of every node (switch one later with 'crane agent switch')
    - write_scopes: Vec<String> - what the nodes may edit
    - laps: u32 - ring laps, and the failures a result edge allows
*/
#[derive(Debug, Clone)]
pub(crate) struct ShapeOptions {
    pub(crate) tenant_id: String,
    pub(crate) repository_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) owner: String,
    pub(crate) nodes: Vec<String>,
    pub(crate) provider: String,
    pub(crate) write_scopes: Vec<String>,
    pub(crate) laps: u32,
}

/** A worker node: it takes work, may hand work on, reports, reads what it is sent, and edits its
 * write scopes when it has any
 * Input
    - id: &str - node id
    - role: &str - role
    - provider: &str - provider
    - owner: &str - owner
    - write_scopes: &[String] - globs it may edit (empty: read-only)
 * Output
    - Node
*/
pub(crate) fn worker(
    id: &str,
    role: &str,
    provider: &str,
    owner: &str,
    write_scopes: &[String],
) -> Node {
    let mut operations = vec![
        "message.send",
        "artifact.read",
        "flow.context.read",
        "work.request",
        "work.accept",
        "work.report",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    if !write_scopes.is_empty() {
        operations.push("checkout.write".into());
    }
    Node {
        id: id.into(),
        role: role.into(),
        provider: provider.into(),
        agent: None,
        owner: owner.into(),
        operations,
        read_scopes: vec!["**".into()],
        write_scopes: write_scopes.to_vec(),
        commands: Vec::new(),
        subscribes: vec![
            Kind::WorkRequest,
            Kind::Completion,
            Kind::Failure,
            Kind::Progress,
            Kind::Context,
            Kind::ChangeSummary,
            Kind::DependencyReady,
            Kind::Cancellation,
        ],
        parent: None,
        delegation_ceiling: Vec::new(),
        budgets: Budgets {
            max_messages: 20,
            max_runtime_seconds: 900,
            max_spend_units: 0,
        },
        approval_required: Vec::new(),
        expires_at: None,
        activation: Activation::Hold,
        result_evidence: Vec::new(),
    }
}

/** A loop bound
 * Input
    - max: u32 - iterations
    - counts: &str - the verdict that counts, or "*" for every message
 * Output
    - LoopBound
*/
pub(crate) fn bound(max: u32, counts: &str) -> LoopBound {
    LoopBound {
        max_iterations: max,
        counts_verdict: counts.into(),
        progress: if counts == "*" {
            "any".into()
        } else {
            "new_revision".into()
        },
        deadline_seconds: 3600,
        exit: "stop_run".into(),
    }
}

/** An edge that hands work from one node to the next
 * Input
    - from: &str - sender
    - to: &str - recipient
    - bound: Option<LoopBound> - its loop bound
 * Output
    - Edge
*/
pub(crate) fn work_edge(from: &str, to: &str, bound: Option<LoopBound>) -> Edge {
    Edge {
        id: format!("e-{from}-{to}"),
        from: from.into(),
        to: to.into(),
        intent: format!("{from} hands work to {to}"),
        kinds: vec![Kind::WorkRequest, Kind::Context, Kind::ChangeSummary],
        condition: None,
        prerequisite: false,
        bound,
        delivery: DeliveryMode::Auto,
    }
}

/** The edge a node's results travel back on, bounded by failures
 * Input
    - from: &str - the node that did the work
    - to: &str - the node that asked for it
    - failures: u32 - failures it allows before the run stops
 * Output
    - Edge
*/
pub(crate) fn result_edge(from: &str, to: &str, failures: u32) -> Edge {
    Edge {
        id: format!("e-{from}-{to}-result"),
        from: from.into(),
        to: to.into(),
        intent: format!("{from} reports the outcome to {to}"),
        kinds: vec![Kind::Completion, Kind::Failure, Kind::Progress],
        condition: None,
        prerequisite: false,
        bound: Some(bound(failures.max(1), "fail")),
        delivery: DeliveryMode::Auto,
    }
}

/** Build a shape
 * Input
    - shape: &str - pipeline, ring, fanout, or blank
    - options: &ShapeOptions - options
 * Output
    - Result<Topology, String> - an error when the shape needs more nodes or is unknown
*/
pub(crate) fn build(shape: &str, options: &ShapeOptions) -> Result<Topology, String> {
    let ids = &options.nodes;
    let laps = options.laps.max(1);
    let node = |id: &str, role: &str| {
        worker(
            id,
            role,
            &options.provider,
            &options.owner,
            &options.write_scopes,
        )
    };
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut joins = Vec::new();
    match shape {
        "blank" => {}
        "pipeline" => {
            if ids.len() < 2 {
                return Err("a pipeline needs at least two nodes: --nodes a,b[,c...]".into());
            }
            for id in ids {
                nodes.push(node(id, "stage"));
            }
            for pair in ids.windows(2) {
                edges.push(work_edge(&pair[0], &pair[1], None));
                edges.push(result_edge(&pair[1], &pair[0], laps));
            }
        }
        "ring" => {
            if ids.len() < 2 {
                return Err("a ring needs at least two nodes: --nodes a,b[,c...]".into());
            }
            for id in ids {
                nodes.push(node(id, "member"));
            }
            for (index, from) in ids.iter().enumerate() {
                let to = &ids[(index + 1) % ids.len()];
                let closing = index + 1 == ids.len();
                let mut forward = work_edge(from, to, closing.then(|| bound(laps, "*")));
                if closing {
                    forward.intent = format!("{from} hands the work back to {to}, closing the ring (at most {laps} lap(s))");
                }
                edges.push(forward);
                edges.push(result_edge(to, from, laps));
            }
        }
        "fanout" => {
            if ids.len() < 3 {
                return Err("a fan-out needs a lead, at least one worker, and a collector: --nodes lead,w1[,w2...],collector".into());
            }
            let lead = &ids[0];
            let collector = &ids[ids.len() - 1];
            let workers = &ids[1..ids.len() - 1];
            nodes.push(node(lead, "lead"));
            for id in workers {
                nodes.push(node(id, "worker"));
                edges.push(work_edge(lead, id, None));
                edges.push(result_edge(id, lead, laps));
            }
            nodes.push(node(collector, "collector"));
            edges.push(work_edge(lead, collector, None));
            edges.push(result_edge(collector, lead, laps));
            joins.push(Join {
                id: format!("j-{collector}"),
                node: collector.clone(),
                mode: JoinMode::All,
                from: workers.to_vec(),
                quorum: None,
                verdict: "pass".into(),
            });
        }
        other => {
            return Err(format!(
                "unknown preset '{other}'; known: review, {}",
                SHAPES.join(", ")
            ))
        }
    }
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    if unique.len() != ids.len() {
        return Err("node ids must be different from each other".into());
    }
    Ok(Topology {
        format: TOPOLOGY_FORMAT.into(),
        tenant_id: options.tenant_id.clone(),
        repository_id: options.repository_id.clone(),
        task_id: options.task_id.clone(),
        nodes,
        edges,
        joins,
        fleets: Vec::new(),
        limits: RunLimits {
            max_hops: 24.max(ids.len() as u32 * 4 * laps),
            max_messages_per_thread: 16,
            deadline_seconds: 4 * 3600,
            max_spend_units: 0,
        },
        completes_on: match shape {
            "pipeline" | "fanout" => ids.last().cloned().into_iter().collect(),
            "ring" => ids.first().cloned().into_iter().collect(),
            _ => Vec::new(),
        },
    })
}

/** Remove a node from a draft with everything that names it: its edges, its joins (or its place in
 * them), and its fleet memberships
 * Input
    - topology: &mut Topology - draft
    - id: &str - node id
 * Output
    - Result<Vec<String>, String> - what was removed with it
*/
pub(crate) fn remove_node(topology: &mut Topology, id: &str) -> Result<Vec<String>, String> {
    if topology.node(id).is_none() {
        return Err(format!("'{id}' is not a node of the draft"));
    }
    let mut removed = Vec::new();
    topology.nodes.retain(|node| node.id != id);
    topology.edges.retain(|edge| {
        let keep = edge.from != id && edge.to != id;
        if !keep {
            removed.push(format!("edge {}", edge.id));
        }
        keep
    });
    topology.joins.retain(|join| {
        let keep = join.node != id;
        if !keep {
            removed.push(format!("join {}", join.id));
        }
        keep
    });
    for join in &mut topology.joins {
        join.from.retain(|from| from != id);
    }
    for fleet in &mut topology.fleets {
        fleet.members.retain(|member| member != id);
    }
    for node in &mut topology.nodes {
        if node.parent.as_deref() == Some(id) {
            node.parent = None;
        }
    }
    Ok(removed)
}
