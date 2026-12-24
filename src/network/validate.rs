// Checks of a topology before it is signed, and the one send decision the broker, 'crane network
// simulate', and the hooks share. Validation distinguishes an allowed communication cycle (a review
// loop closed by a bounded edge) from an impossible circular prerequisite, and names the exact
// path of either. Findings and reasons carry stable codes and come in a deterministic order.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use super::model::{capabilities, Kind, Node, Topology, ADMIN_OPERATIONS, OPERATIONS, PROVIDERS};
use crate::telemetry::model::Decision;

/** One validation finding
 * Fields
    - severity: &'static str - error (blocks approval) or warning
    - code: String - stable reason code
    - message: String - plain-language explanation
    - path: Vec<String> - the exact node path of a cycle, when the finding is about one
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Finding {
    pub(crate) severity: &'static str,
    pub(crate) code: String,
    pub(crate) message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) path: Vec<String>,
}

/** Build an error finding
 * Input
    - code: &str - reason code
    - message: String - explanation
 * Output
    - Finding
*/
fn error(code: &str, message: String) -> Finding {
    Finding {
        severity: "error",
        code: code.into(),
        message,
        path: Vec::new(),
    }
}

/** Build a warning finding
 * Input
    - code: &str - reason code
    - message: String - explanation
 * Output
    - Finding
*/
fn warning(code: &str, message: String) -> Finding {
    Finding {
        severity: "warning",
        code: code.into(),
        message,
        path: Vec::new(),
    }
}

/** Operations a well-known role may never hold, whatever the topology says */
const ROLE_FORBIDDEN: &[(&str, &[&str])] = &[
    ("reviewer", &["checkout.write", "work.request", "suite.run"]),
    ("tester", &["checkout.write"]),
];

/** Validate a topology
 * Input
    - topology: &Topology - the topology
    - now_seconds: u64 - Unix seconds (for expiry warnings)
 * Output
    - Vec<Finding> errors first, then by code and message
*/
pub(crate) fn validate(topology: &Topology, now_seconds: u64) -> Vec<Finding> {
    let mut findings = Vec::new();
    if topology.format != super::model::TOPOLOGY_FORMAT {
        findings.push(error(
            "TOPOLOGY_FORMAT",
            format!(
                "the topology's format is '{}', expected '{}'",
                topology.format,
                super::model::TOPOLOGY_FORMAT
            ),
        ));
    }
    if topology.tenant_id.trim().is_empty() || topology.repository_id.trim().is_empty() {
        findings.push(error(
            "SCOPE_MISSING",
            "the topology must name its tenant and repository".into(),
        ));
    }
    if topology.nodes.is_empty() {
        findings.push(error("NO_NODES", "the topology has no nodes".into()));
    }
    let known_operations = OPERATIONS
        .iter()
        .map(|(id, _)| *id)
        .collect::<BTreeSet<_>>();
    let mut ids = BTreeSet::new();
    for node in &topology.nodes {
        if !ids.insert(node.id.as_str()) {
            findings.push(error(
                "DUPLICATE_NODE",
                format!("node '{}' is declared twice", node.id),
            ));
        }
        if !valid_name(&node.id) {
            findings.push(error(
                "NODE_NAME",
                format!(
                    "node name '{}' must be 1-40 lowercase letters, digits, or '-'",
                    node.id
                ),
            ));
        }
        if !PROVIDERS.contains(&node.provider.as_str()) {
            findings.push(error(
                "UNKNOWN_PROVIDER",
                format!(
                    "node '{}' names provider '{}'; known providers: {}",
                    node.id,
                    node.provider,
                    PROVIDERS.join(", ")
                ),
            ));
        }
        if node.owner.trim().is_empty() {
            findings.push(error(
                "OWNER_MISSING",
                format!("node '{}' has no owner", node.id),
            ));
        }
        for operation in &node.operations {
            if ADMIN_OPERATIONS.contains(&operation.as_str()) {
                findings.push(error(
                    "ADMIN_OPERATION",
                    format!("node '{}' is given '{operation}', which only a person with an admin key performs; remove it", node.id),
                ));
            } else if !known_operations.contains(operation.as_str()) {
                findings.push(error(
                    "UNKNOWN_OPERATION",
                    format!(
                        "node '{}' is given unknown operation '{operation}'",
                        node.id
                    ),
                ));
            }
        }
        for (role, forbidden) in ROLE_FORBIDDEN {
            if node.role == *role {
                for operation in forbidden.iter().filter(|operation| node.allows(operation)) {
                    findings.push(error(
                        "ROLE_CONFLICT",
                        format!(
                            "node '{}' has role {role}, which may not hold '{operation}'",
                            node.id
                        ),
                    ));
                }
            }
        }
        if !node.write_scopes.is_empty() && !node.allows("checkout.write") {
            findings.push(warning(
                "WRITE_SCOPE_UNUSED",
                format!(
                    "node '{}' lists write scopes but not 'checkout.write', so it can edit nothing",
                    node.id
                ),
            ));
        }
        if node.allows("checkout.write") && node.write_scopes.is_empty() {
            findings.push(warning(
                "WRITE_SCOPE_EMPTY",
                format!(
                    "node '{}' may write but lists no write scopes, so it can edit nothing",
                    node.id
                ),
            ));
        }
        if !node.commands.is_empty() && !node.allows("suite.run") {
            findings.push(error(
                "COMMANDS_WITHOUT_SUITE",
                format!("node '{}' lists commands but not 'suite.run'", node.id),
            ));
        }
        if node.activation == super::model::Activation::Wake && !capabilities(&node.provider).wake {
            findings.push(warning(
                "WAKE_UNSUPPORTED",
                format!("node '{}' asks to be woken, but provider '{}' cannot be woken; queued messages wait for its next contact (WAITING_FOR_AGENT)", node.id, node.provider),
            ));
        } else if node.activation == super::model::Activation::Wake {
            findings.push(warning(
                "WAKE_NEEDS_WRAPPER",
                format!("node '{}' is woken only while 'crane agent wrap {} --wake -- {}' runs; without it, queued messages wait (WAITING_FOR_AGENT)", node.id, node.id, capabilities(&node.provider).wake_with),
            ));
        }
        if node
            .expires_at
            .is_some_and(|expires| expires <= now_seconds)
        {
            findings.push(warning(
                "NODE_EXPIRED",
                format!(
                    "node '{}' has expired; it can neither send nor receive",
                    node.id
                ),
            ));
        }
        if node.budgets.max_messages == 0 || node.budgets.max_runtime_seconds == 0 {
            findings.push(error(
                "BUDGET_INVALID",
                format!(
                    "node '{}' needs a message budget and a lease time above zero",
                    node.id
                ),
            ));
        }
    }
    findings.extend(delegation_findings(topology));
    let mut edge_ids = BTreeSet::new();
    for edge in &topology.edges {
        if !edge_ids.insert(edge.id.as_str()) {
            findings.push(error(
                "DUPLICATE_EDGE",
                format!("edge '{}' is declared twice", edge.id),
            ));
        }
        // An edge may address a fleet ("fleet:ID"): every member must be a permitted recipient
        let members = match edge.to.strip_prefix("fleet:") {
            Some(fleet) => topology
                .fleets
                .iter()
                .find(|item| item.id == fleet)
                .map(|item| {
                    item.members
                        .iter()
                        .filter_map(|member| topology.node(member))
                        .collect::<Vec<_>>()
                }),
            None => topology.node(&edge.to).map(|node| vec![node]),
        };
        let (Some(from), Some(members)) = (
            topology.node(&edge.from),
            members.filter(|members| !members.is_empty()),
        ) else {
            findings.push(error(
                "UNKNOWN_NODE",
                format!(
                    "edge '{}' connects '{}' to '{}', and one of them is not a node or fleet",
                    edge.id, edge.from, edge.to
                ),
            ));
            continue;
        };
        if edge.from == edge.to {
            findings.push(error(
                "SELF_EDGE",
                format!("edge '{}' connects '{}' to itself", edge.id, edge.from),
            ));
        }
        if edge.kinds.is_empty() {
            findings.push(error(
                "EMPTY_KINDS",
                format!("edge '{}' carries no message kinds", edge.id),
            ));
        }
        for kind in &edge.kinds {
            if !from.allows(kind.operation()) {
                findings.push(error(
                    "SENDER_LACKS_OPERATION",
                    format!(
                        "edge '{}' carries {} from '{}', which lacks '{}'",
                        edge.id,
                        kind.name(),
                        from.id,
                        kind.operation()
                    ),
                ));
            }
            for to in &members {
                if !to.subscribes.contains(kind) {
                    findings.push(warning(
                        "NOT_SUBSCRIBED",
                        format!(
                            "edge '{}' carries {} to '{}', which does not subscribe to it",
                            edge.id,
                            kind.name(),
                            to.id
                        ),
                    ));
                }
            }
        }
        if let Some(bound) = &edge.bound {
            if bound.max_iterations == 0 || bound.max_iterations > 10 {
                findings.push(error(
                    "LOOP_BOUND_INVALID",
                    format!(
                        "edge '{}' allows {} iterations; a loop needs 1 to 10",
                        edge.id, bound.max_iterations
                    ),
                ));
            }
            if bound.progress != "new_revision" && bound.progress != "any" {
                findings.push(error(
                    "LOOP_BOUND_INVALID",
                    format!("edge '{}' names progress signal '{}'; the supported signals are new_revision (a new patch) and any (every message counts toward the bound)", edge.id, bound.progress),
                ));
            }
            if bound.exit != "stop_run" {
                findings.push(error(
                    "LOOP_BOUND_INVALID",
                    format!(
                        "edge '{}' names exit action '{}'; the supported action is stop_run",
                        edge.id, bound.exit
                    ),
                ));
            }
            if bound.deadline_seconds == 0 || bound.counts_verdict.trim().is_empty() {
                findings.push(error(
                    "LOOP_BOUND_INVALID",
                    format!("edge '{}' needs a deadline and the verdict that counts as an iteration (an entry condition)", edge.id),
                ));
            }
        }
    }
    let fleets = topology
        .fleets
        .iter()
        .map(|fleet| (fleet.id.as_str(), fleet))
        .collect::<BTreeMap<_, _>>();
    for fleet in &topology.fleets {
        let mut seen = BTreeSet::new();
        for member in &fleet.members {
            if topology.node(member).is_none() {
                findings.push(error(
                    "UNKNOWN_NODE",
                    format!("fleet '{}' lists '{member}', which is not a node", fleet.id),
                ));
            }
            if !seen.insert(member) {
                findings.push(error(
                    "DUPLICATE_MEMBER",
                    format!("fleet '{}' lists '{member}' twice", fleet.id),
                ));
            }
        }
    }
    for id in &topology.completes_on {
        if topology.node(id).is_none() {
            findings.push(error(
                "UNKNOWN_NODE",
                format!("completes_on names '{id}', which is not a node"),
            ));
        }
    }
    for join in &topology.joins {
        if topology.node(&join.node).is_none() {
            findings.push(error(
                "UNKNOWN_NODE",
                format!(
                    "join '{}' holds '{}', which is not a node",
                    join.id, join.node
                ),
            ));
        }
        let eligible = eligible(topology, &join.from);
        for source in &join.from {
            let known = match source.strip_prefix("fleet:") {
                Some(fleet) => fleets.contains_key(fleet),
                None => topology.node(source).is_some(),
            };
            if !known {
                findings.push(error(
                    "UNKNOWN_NODE",
                    format!(
                        "join '{}' waits for '{source}', which is not a node or fleet",
                        join.id
                    ),
                ));
            }
        }
        let needed = match join.mode {
            super::model::JoinMode::All => eligible.len() as u32,
            super::model::JoinMode::Any => 1,
            super::model::JoinMode::Quorum => join.quorum.unwrap_or(0),
        };
        if needed == 0 || needed as usize > eligible.len() {
            findings.push(error(
                "JOIN_UNSATISFIABLE",
                format!(
                    "join '{}' needs {needed} distinct result(s) but only {} eligible node(s) exist ({})",
                    join.id,
                    eligible.len(),
                    eligible.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        if join.verdict.trim().is_empty() {
            findings.push(error(
                "JOIN_VERDICT",
                format!("join '{}' names no verdict", join.id),
            ));
        }
    }
    let limits = &topology.limits;
    if limits.max_hops == 0
        || limits.max_hops > 1000
        || limits.deadline_seconds == 0
        || limits.max_messages_per_thread == 0
    {
        findings.push(error(
            "LIMITS_INVALID",
            "run limits need 1-1000 hops, a message limit per thread, and a deadline".into(),
        ));
    }
    // An impossible circular prerequisite: nodes that each wait for the other's result
    let mut waits: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in topology.edges.iter().filter(|edge| edge.prerequisite) {
        for to in eligible(topology, std::slice::from_ref(&edge.to)) {
            waits.entry(edge.from.clone()).or_default().insert(to);
        }
    }
    for join in &topology.joins {
        for source in eligible(topology, &join.from) {
            waits.entry(source).or_default().insert(join.node.clone());
        }
    }
    if let Some(path) = first_cycle(&waits) {
        findings.push(Finding {
            path: path.clone(),
            ..error(
                "DEPENDENCY_CYCLE",
                format!(
                    "these nodes wait for each other's results, so none can start: {}",
                    path.join(" -> ")
                ),
            )
        });
    }
    // A communication cycle is allowed only when a bounded edge closes it
    let mut talks: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for edge in topology.edges.iter().filter(|edge| edge.bound.is_none()) {
        for to in eligible(topology, std::slice::from_ref(&edge.to)) {
            talks.entry(edge.from.clone()).or_default().insert(to);
        }
    }
    if let Some(path) = first_cycle(&talks) {
        findings.push(Finding {
            path: path.clone(),
            ..error(
                "LOOP_UNBOUNDED",
                format!(
                    "messages can circle without a bound: {}; give one edge of the cycle a loop bound (iterations, progress signal, deadline, exit)",
                    path.join(" -> ")
                ),
            )
        });
    }
    findings.sort_by(|a, b| {
        (a.severity != "error", &a.code, &a.message).cmp(&(
            b.severity != "error",
            &b.code,
            &b.message,
        ))
    });
    findings
}

/** Delegation checks: a child holds a subset of what its parent may delegate
 * Input
    - topology: &Topology - the topology
 * Output
    - Vec<Finding>
*/
fn delegation_findings(topology: &Topology) -> Vec<Finding> {
    let mut findings = Vec::new();
    let parents = topology
        .nodes
        .iter()
        .filter_map(|node| Some((node.id.clone(), BTreeSet::from([node.parent.clone()?]))))
        .collect::<BTreeMap<_, _>>();
    if let Some(path) = first_cycle(&parents) {
        findings.push(Finding {
            path: path.clone(),
            ..error(
                "PARENT_CYCLE",
                format!("delegation circles back: {}", path.join(" -> ")),
            )
        });
    }
    for node in &topology.nodes {
        let Some(parent_id) = &node.parent else {
            continue;
        };
        let Some(parent) = topology.node(parent_id) else {
            findings.push(error(
                "UNKNOWN_NODE",
                format!(
                    "node '{}' names parent '{parent_id}', which is not a node",
                    node.id
                ),
            ));
            continue;
        };
        for operation in &node.operations {
            if !(parent.allows(operation) && parent.delegation_ceiling.contains(operation)) {
                findings.push(error(
                    "DELEGATION_EXCEEDS_PARENT",
                    format!("node '{}' holds '{operation}', which its parent '{}' cannot delegate (a child gets a subset of its delegator's authority)", node.id, parent.id),
                ));
            }
        }
        for (child, theirs, what) in [
            (&node.write_scopes, &parent.write_scopes, "write"),
            (&node.read_scopes, &parent.read_scopes, "read"),
        ] {
            for scope in child {
                if !theirs.iter().any(|pattern| covers(pattern, scope)) {
                    findings.push(error(
                        "DELEGATION_EXCEEDS_PARENT",
                        format!("node '{}' may {what} '{scope}', outside its parent '{}''s {what} scopes", node.id, parent.id),
                    ));
                }
            }
        }
    }
    findings
}

/** Whether a scope pattern covers another (equal, a match-everything pattern, or the other is a
 * path the pattern matches)
 * Input
    - pattern: &str - wider scope
    - scope: &str - narrower scope
 * Output
    - bool
*/
fn covers(pattern: &str, scope: &str) -> bool {
    pattern == scope
        || pattern == "**"
        || crate::platform::glob::matches(
            pattern,
            scope.trim_end_matches("**").trim_end_matches('/'),
        )
}

/** Whether a node name is valid
 * Input
    - name: &str - name
 * Output
    - bool
*/
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

/** The nodes a join's sources stand for, with fleets expanded
 * Input
    - topology: &Topology - the topology
    - sources: &[String] - node ids or "fleet:ID"
 * Output
    - BTreeSet<String>
*/
pub(crate) fn eligible(topology: &Topology, sources: &[String]) -> BTreeSet<String> {
    let mut nodes = BTreeSet::new();
    for source in sources {
        match source.strip_prefix("fleet:") {
            Some(fleet) => {
                if let Some(fleet) = topology.fleets.iter().find(|item| item.id == fleet) {
                    nodes.extend(fleet.members.iter().cloned());
                }
            }
            None => {
                nodes.insert(source.clone());
            }
        }
    }
    nodes
}

/** The first cycle of a directed graph, found in a deterministic order
 * Input
    - graph: &BTreeMap<String, BTreeSet<String>> - adjacency
 * Output
    - Option<Vec<String>> the cycle's nodes, starting and ending at the same node
*/
pub(crate) fn first_cycle(graph: &BTreeMap<String, BTreeSet<String>>) -> Option<Vec<String>> {
    /** Depth-first search that stops at the first back edge
     * Input
        - node: &str - current node
        - graph: &BTreeMap<String, BTreeSet<String>> - adjacency
        - stack: &mut Vec<String> - path from the root
        - done: &mut BTreeSet<String> - fully explored nodes
     * Output
        - Option<Vec<String>>
    */
    fn visit(
        node: &str,
        graph: &BTreeMap<String, BTreeSet<String>>,
        stack: &mut Vec<String>,
        done: &mut BTreeSet<String>,
    ) -> Option<Vec<String>> {
        if let Some(position) = stack.iter().position(|item| item == node) {
            let mut cycle = stack[position..].to_vec();
            cycle.push(node.to_string());
            return Some(cycle);
        }
        if done.contains(node) {
            return None;
        }
        stack.push(node.to_string());
        for next in graph.get(node).into_iter().flatten() {
            if let Some(cycle) = visit(next, graph, stack, done) {
                return Some(cycle);
            }
        }
        stack.pop();
        done.insert(node.to_string());
        None
    }
    let mut done = BTreeSet::new();
    for node in graph.keys() {
        if let Some(cycle) = visit(node, graph, &mut Vec::new(), &mut done) {
            return Some(cycle);
        }
    }
    None
}

/** One reason of a send decision
 * Fields
    - code: String - stable reason code
    - message: String - plain-language explanation
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Reason {
    pub(crate) code: String,
    pub(crate) message: String,
}

/** The decision about one message, before anything is stored
 * Fields
    - decision: Decision - ALLOW, REQUIRE_APPROVAL, or DENY
    - edge: Option<String> - the edge that permits it
    - reasons: Vec<Reason> - why, in the order checked
    - next: String - the allowed next action
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SendDecision {
    pub(crate) decision: Decision,
    pub(crate) edge: Option<String>,
    pub(crate) reasons: Vec<Reason>,
    pub(crate) next: String,
}

/** Decide whether a node may send a kind of message to another, from the signed topology only;
 * the payload is untrusted data and grants nothing (a requested grant can only narrow what the
 * recipient's own node policy allows)
 * Input
    - topology: &Topology - signed topology
    - from: &str - sender (from its credential)
    - to: &str - recipient
    - kind: Kind - message kind
    - payload: &Value - the message's payload
    - now_seconds: u64 - Unix seconds
 * Output
    - SendDecision
*/
pub(crate) fn authorize_send(
    topology: &Topology,
    from: &str,
    to: &str,
    kind: Kind,
    payload: &Value,
    now_seconds: u64,
) -> SendDecision {
    let deny = |code: &str, message: String, next: &str| SendDecision {
        decision: Decision::Deny,
        edge: None,
        reasons: vec![Reason {
            code: code.into(),
            message,
        }],
        next: next.into(),
    };
    let Some(sender) = topology.node(from) else {
        return deny(
            "UNKNOWN_NODE",
            format!("'{from}' is not a node of this network"),
            "ask the owner to add the node and approve the topology",
        );
    };
    let Some(recipient) = topology.node(to) else {
        return deny(
            "UNKNOWN_RECIPIENT",
            format!("'{to}' is not a node of this network"),
            "address a node listed by 'crane agent list'",
        );
    };
    for node in [sender, recipient] {
        if node
            .expires_at
            .is_some_and(|expires| expires <= now_seconds)
        {
            return deny(
                "NODE_EXPIRED",
                format!("node '{}' has expired", node.id),
                "ask the owner to renew the node in the topology",
            );
        }
    }
    let operation = kind.operation();
    if !sender.allows(operation) {
        return deny(
            "OPERATION_NOT_ALLOWED",
            format!(
                "'{from}' ({}) may not '{operation}', which sending {} needs",
                sender.role,
                kind.name()
            ),
            "send a kind your node allows, or request the operation from the owner",
        );
    }
    let edges = topology.edges_for(from, to, kind);
    if edges.is_empty() {
        return deny(
            "NO_EDGE",
            format!(
                "no edge from '{from}' to '{to}' carries {}; an edge permits only its declared communication",
                kind.name()
            ),
            "send along a declared edge ('crane network show' lists them)",
        );
    }
    let verdict = payload["verdict"].as_str();
    let edge = edges.iter().find(|edge| match &edge.condition {
        Some(condition) => verdict == Some(condition.as_str()),
        None => true,
    });
    let Some(edge) = edge else {
        return deny(
            "CONDITION_NOT_MET",
            format!(
                "the edges from '{from}' to '{to}' carry {} only with verdict {}",
                kind.name(),
                edges
                    .iter()
                    .filter_map(|edge| edge.condition.clone())
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
            "send the message with a verdict the edge allows",
        );
    };
    if !recipient.subscribes.contains(&kind) {
        return deny(
            "NOT_SUBSCRIBED",
            format!("'{to}' does not accept {}", kind.name()),
            "send a kind the recipient subscribes to",
        );
    }
    if kind.is_request() {
        if !recipient.allows("work.accept") {
            return deny(
                "RECIPIENT_CANNOT_ACCEPT",
                format!("'{to}' may not accept requests"),
                "send the request to a node that accepts work",
            );
        }
        if kind == Kind::InspectionRequest && !recipient.allows("inspection.result") {
            return deny(
                "RECIPIENT_CANNOT_INSPECT",
                format!("'{to}' may not return inspection results"),
                "ask a node that inspects",
            );
        }
        if let Some(reason) = grant_problem(topology, sender, recipient, payload) {
            return SendDecision {
                decision: Decision::Deny,
                edge: Some(edge.id.clone()),
                reasons: vec![reason],
                next: "ask for work the recipient's own signed node policy already allows".into(),
            };
        }
    }
    let mut reasons = vec![Reason {
        code: "EDGE_PERMITS".into(),
        message: format!(
            "edge '{}' ({}) permits {} from '{from}' to '{to}'",
            edge.id,
            edge.intent,
            kind.name()
        ),
    }];
    if sender
        .approval_required
        .iter()
        .any(|item| item == operation)
    {
        reasons.push(Reason {
            code: "APPROVAL_REQUIRED".into(),
            message: format!("'{operation}' of '{from}' needs a person's approval first"),
        });
        return SendDecision {
            decision: Decision::RequireApproval,
            edge: Some(edge.id.clone()),
            reasons,
            next: "a person approves it with an admin key".into(),
        };
    }
    SendDecision {
        decision: Decision::Allow,
        edge: Some(edge.id.clone()),
        reasons,
        next: String::new(),
    }
}

/** Why a requested grant is refused: a message never grants tool access; the operations and write
 * scopes it asks for must already be the recipient's, and for delegated work also within what the
 * delegator may hand down
 * Input
    - topology: &Topology - signed topology
    - sender: &Node - delegator or peer
    - recipient: &Node - recipient
    - payload: &Value - payload, with optional "grant" {operations, write_scopes}
 * Output
    - Option<Reason>
*/
fn grant_problem(
    _topology: &Topology,
    sender: &Node,
    recipient: &Node,
    payload: &Value,
) -> Option<Reason> {
    let grant = &payload["grant"];
    let operations = strings(&grant["operations"]);
    let scopes = strings(&grant["write_scopes"]);
    let delegated = recipient.parent.as_deref() == Some(sender.id.as_str());
    for operation in &operations {
        if !recipient.allows(operation) {
            return Some(Reason {
                code: "RECIPIENT_NOT_AUTHORIZED".into(),
                message: format!("'{}' is not authorized for '{operation}' by its own signed policy; a message cannot grant it (no proxy for a forbidden action)", recipient.id),
            });
        }
        if delegated && !(sender.allows(operation) && sender.delegation_ceiling.contains(operation))
        {
            return Some(Reason {
                code: "DELEGATION_EXCEEDS_SCOPE".into(),
                message: format!("'{}' cannot delegate '{operation}': delegated work gets a subset of the delegator's authority", sender.id),
            });
        }
    }
    for scope in &scopes {
        if !recipient
            .write_scopes
            .iter()
            .any(|pattern| covers(pattern, scope))
        {
            return Some(Reason {
                code: "RECIPIENT_NOT_AUTHORIZED".into(),
                message: format!(
                    "'{}' may not write '{scope}' under its own signed policy",
                    recipient.id
                ),
            });
        }
        if delegated
            && !sender
                .write_scopes
                .iter()
                .any(|pattern| covers(pattern, scope))
        {
            return Some(Reason {
                code: "DELEGATION_EXCEEDS_SCOPE".into(),
                message: format!(
                    "'{}' cannot delegate writing '{scope}', which it may not write itself",
                    sender.id
                ),
            });
        }
    }
    None
}

/** The strings of a JSON array (other values are ignored)
 * Input
    - value: &Value - array
 * Output
    - Vec<String>
*/
pub(crate) fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/** The permission changes between two topologies, one line each, in a stable order
 * Input
    - before: Option<&Topology> - active topology, if any
    - after: &Topology - proposed topology
 * Output
    - Vec<String> lines starting with "+", "-", or "~"
*/
pub(crate) fn diff(before: Option<&Topology>, after: &Topology) -> Vec<String> {
    let mut lines = Vec::new();
    let empty = Vec::new();
    let old_nodes = before.map_or(&empty, |topology| &topology.nodes);
    for node in &after.nodes {
        match old_nodes.iter().find(|old| old.id == node.id) {
            None => lines.push(format!(
                "+ node {} ({}, {}): operations {}; writes {}; reads {}",
                node.id,
                node.role,
                node.provider,
                join(&node.operations),
                join(&node.write_scopes),
                join(&node.read_scopes)
            )),
            Some(old) => {
                for (what, new, previous) in [
                    ("operations", &node.operations, &old.operations),
                    ("write scopes", &node.write_scopes, &old.write_scopes),
                    ("read scopes", &node.read_scopes, &old.read_scopes),
                    ("commands", &node.commands, &old.commands),
                    (
                        "delegation ceiling",
                        &node.delegation_ceiling,
                        &old.delegation_ceiling,
                    ),
                ] {
                    for added in new.iter().filter(|item| !previous.contains(item)) {
                        lines.push(format!("+ {} {what}: {added}", node.id));
                    }
                    for removed in previous.iter().filter(|item| !new.contains(item)) {
                        lines.push(format!("- {} {what}: {removed}", node.id));
                    }
                }
                if node.provider != old.provider || node.role != old.role {
                    lines.push(format!(
                        "~ node {}: {} {} -> {} {}",
                        node.id, old.role, old.provider, node.role, node.provider
                    ));
                }
            }
        }
    }
    for old in old_nodes {
        if after.node(&old.id).is_none() {
            lines.push(format!("- node {} ({})", old.id, old.role));
        }
    }
    let old_edges = before.map_or(Vec::new(), |topology| topology.edges.clone());
    for edge in &after.edges {
        let kinds = edge
            .kinds
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>()
            .join(", ");
        match old_edges.iter().find(|old| old.id == edge.id) {
            None => lines.push(format!(
                "+ edge {} {} -> {}: {kinds}{}",
                edge.id,
                edge.from,
                edge.to,
                edge.bound
                    .as_ref()
                    .map(|bound| format!(" (loop at most {}x)", bound.max_iterations))
                    .unwrap_or_default()
            )),
            Some(old) if old != edge => lines.push(format!(
                "~ edge {} {} -> {}: {kinds}",
                edge.id, edge.from, edge.to
            )),
            Some(_) => {}
        }
    }
    for old in &old_edges {
        if !after.edges.iter().any(|edge| edge.id == old.id) {
            lines.push(format!("- edge {} {} -> {}", old.id, old.from, old.to));
        }
    }
    let old_joins = before
        .map(|topology| topology.joins.clone())
        .unwrap_or_default();
    for join in &after.joins {
        let line = format!(
            "{} holds {} until {:?} of {} return '{}'",
            join.id,
            join.node,
            join.mode,
            join.from.join(", "),
            join.verdict
        );
        match old_joins.iter().find(|old| old.id == join.id) {
            None => lines.push(format!("+ join {line}")),
            Some(old) if old != join => lines.push(format!("~ join {line}")),
            Some(_) => {}
        }
    }
    for old in old_joins
        .iter()
        .filter(|old| !after.joins.iter().any(|join| join.id == old.id))
    {
        lines.push(format!("- join {} on {}", old.id, old.node));
    }
    let old_fleets = before
        .map(|topology| topology.fleets.clone())
        .unwrap_or_default();
    for fleet in &after.fleets {
        let line = format!("{}: members {}", fleet.id, join(&fleet.members));
        match old_fleets.iter().find(|old| old.id == fleet.id) {
            None => lines.push(format!("+ fleet {line}")),
            Some(old) if old != fleet => lines.push(format!("~ fleet {line}")),
            Some(_) => {}
        }
    }
    for old in old_fleets
        .iter()
        .filter(|old| !after.fleets.iter().any(|fleet| fleet.id == old.id))
    {
        lines.push(format!("- fleet {}", old.id));
    }
    if before.map(|topology| &topology.limits) != Some(&after.limits) {
        lines.push(format!(
            "~ run limits: {} hops, {} messages per thread, deadline {}s",
            after.limits.max_hops,
            after.limits.max_messages_per_thread,
            after.limits.deadline_seconds
        ));
    }
    lines
}

/** Join a list for display
 * Input
    - items: &[String] - items
 * Output
    - String ("none" when empty)
*/
fn join(items: &[String]) -> String {
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}
