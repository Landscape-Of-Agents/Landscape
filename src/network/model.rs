// The agent network contract (crane-network/v1): the signed topology (nodes, edges, joins, fleets,
// run limits), the message envelope, typed message kinds with their limits, the operation catalog,
// provider capabilities, and the three-node review preset. Every surface (CLI, hooks, broker, VS Code,
// DataSea) reads and writes these shapes; nothing here grants authority by itself: the broker and the
// hooks decide from the signed topology at the trusted boundary.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/** Name and version of the domain contract every surface speaks */
pub(crate) const CONTRACT: &str = "crane-network/v1";

/** Format of the signed topology */
pub(crate) const TOPOLOGY_FORMAT: &str = "crane-network-topology/v1";

/** Version of the message envelope */
pub(crate) const MESSAGE_SCHEMA: u32 = 1;

/** Operations that only a person with an admin key performs; never assignable to a node */
pub(crate) const ADMIN_OPERATIONS: &[&str] = &[
    "policy.sign",
    "policy.change",
    "node.control",
    "scope.approve",
    "run.unbounded",
];

/** Typed operations a node may be allowed, with what each lets it do */
pub(crate) const OPERATIONS: &[(&str, &str)] = &[
    (
        "message.send",
        "send context, metadata, change summaries, and dependency notices",
    ),
    (
        "artifact.read",
        "read a restricted artifact (a patch or evidence) addressed to it",
    ),
    (
        "flow.context.read",
        "fetch the Flow context that matches the subject",
    ),
    (
        "inspection.request",
        "ask another node to inspect an exact patch",
    ),
    (
        "inspection.result",
        "return a structured finding for an inspection it accepted",
    ),
    ("work.request", "hand work to another node"),
    ("work.accept", "accept (lease) a request addressed to it"),
    (
        "work.report",
        "report progress, acceptance, completion, or failure",
    ),
    (
        "checkout.write",
        "edit files of the checkout inside its write scopes",
    ),
    (
        "suite.run",
        "run the commands its node lists (the approved suite)",
    ),
    (
        "approval.request",
        "ask a person for an approval (never grants it)",
    ),
];

/** Message kinds
 * Variants
    - Context - background for a recipient
    - Metadata - labels about the thread
    - Progress - progress of accepted work
    - DependencyReady - a prerequisite is satisfied
    - ChangeSummary - what a patch changes
    - InspectionRequest - inspect an exact patch
    - InspectionResult - the structured finding of an inspection
    - WorkRequest - do a piece of work
    - WorkAcceptance - the work was accepted
    - Failure - the work failed
    - Cancellation - the work is cancelled
    - Completion - the work completed
    - ApprovalRequest - a person is asked to approve something
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) enum Kind {
    #[serde(rename = "context")]
    Context,
    #[serde(rename = "metadata")]
    Metadata,
    #[serde(rename = "progress")]
    Progress,
    #[serde(rename = "dependency.ready")]
    DependencyReady,
    #[serde(rename = "change.summary")]
    ChangeSummary,
    #[serde(rename = "inspection.request")]
    InspectionRequest,
    #[serde(rename = "inspection.result")]
    InspectionResult,
    #[serde(rename = "work.request")]
    WorkRequest,
    #[serde(rename = "work.acceptance")]
    WorkAcceptance,
    #[serde(rename = "failure")]
    Failure,
    #[serde(rename = "cancellation")]
    Cancellation,
    #[serde(rename = "completion")]
    Completion,
    #[serde(rename = "approval.request")]
    ApprovalRequest,
}

/** Limits of one message kind
 * Fields
    - max_payload_bytes: usize - largest serialized payload
    - classification: &'static str - internal or restricted (restricted kinds carry references)
    - retention_days: u32 - how long the broker keeps it after it is terminal
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KindLimits {
    pub(crate) max_payload_bytes: usize,
    pub(crate) classification: &'static str,
    pub(crate) retention_days: u32,
}

impl Kind {
    /** Every kind, in a stable order */
    pub(crate) const ALL: [Kind; 13] = [
        Kind::Context,
        Kind::Metadata,
        Kind::Progress,
        Kind::DependencyReady,
        Kind::ChangeSummary,
        Kind::InspectionRequest,
        Kind::InspectionResult,
        Kind::WorkRequest,
        Kind::WorkAcceptance,
        Kind::Failure,
        Kind::Cancellation,
        Kind::Completion,
        Kind::ApprovalRequest,
    ];

    /** The kind's wire name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Context => "context",
            Kind::Metadata => "metadata",
            Kind::Progress => "progress",
            Kind::DependencyReady => "dependency.ready",
            Kind::ChangeSummary => "change.summary",
            Kind::InspectionRequest => "inspection.request",
            Kind::InspectionResult => "inspection.result",
            Kind::WorkRequest => "work.request",
            Kind::WorkAcceptance => "work.acceptance",
            Kind::Failure => "failure",
            Kind::Cancellation => "cancellation",
            Kind::Completion => "completion",
            Kind::ApprovalRequest => "approval.request",
        }
    }

    /** Read a kind from its wire name
     * Input
        - text: &str - wire name
     * Output
        - Result<Kind, String>
    */
    pub(crate) fn parse(text: &str) -> Result<Kind, String> {
        Kind::ALL
            .into_iter()
            .find(|kind| kind.name() == text)
            .ok_or_else(|| {
                format!(
                    "UNKNOWN_KIND: '{text}' is not a message kind ({})",
                    Kind::ALL.map(Kind::name).join(", ")
                )
            })
    }

    /** The operation a sender needs to send this kind
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn operation(self) -> &'static str {
        match self {
            Kind::InspectionRequest => "inspection.request",
            Kind::InspectionResult => "inspection.result",
            Kind::WorkRequest => "work.request",
            Kind::ApprovalRequest => "approval.request",
            Kind::WorkAcceptance | Kind::Progress | Kind::Completion | Kind::Failure => {
                "work.report"
            }
            Kind::Context
            | Kind::Metadata
            | Kind::DependencyReady
            | Kind::ChangeSummary
            | Kind::Cancellation => "message.send",
        }
    }

    /** Size, classification, and retention limits of the kind
     * Input
        - None (uses self)
     * Output
        - KindLimits
    */
    pub(crate) fn limits(self) -> KindLimits {
        let (max_payload_bytes, classification, retention_days) = match self {
            Kind::Metadata | Kind::Progress | Kind::DependencyReady | Kind::WorkAcceptance => {
                (2 * 1024, "internal", 7)
            }
            Kind::Cancellation | Kind::Failure | Kind::Completion => (8 * 1024, "internal", 30),
            Kind::Context | Kind::ChangeSummary | Kind::ApprovalRequest => {
                (8 * 1024, "restricted", 30)
            }
            Kind::InspectionRequest | Kind::WorkRequest => (4 * 1024, "restricted", 30),
            Kind::InspectionResult => (16 * 1024, "restricted", 90),
        };
        KindLimits {
            max_payload_bytes,
            classification,
            retention_days,
        }
    }

    /** Whether the kind asks for work that a recipient accepts (leases)
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn is_request(self) -> bool {
        matches!(
            self,
            Kind::InspectionRequest | Kind::WorkRequest | Kind::ApprovalRequest
        )
    }

    /** Whether the kind answers a request (sent with 'reply')
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn is_result(self) -> bool {
        matches!(
            self,
            Kind::InspectionResult | Kind::Completion | Kind::Failure
        )
    }
}

/** What a queued message does to a provider that is not connected
 * Variants
    - Hold - keep it for the agent's next authorized contact (never starts a model call)
    - Wake - wake the agent, only where its provider can be woken
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Activation {
    #[default]
    Hold,
    Wake,
}

/** Time, message, and spend budgets of one node
 * Fields
    - max_messages: u32 - messages it may send per run
    - max_runtime_seconds: u64 - how long a lease it holds lasts
    - max_spend_units: u64 - spend it may report per run (0 = none allowed)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Budgets {
    pub(crate) max_messages: u32,
    pub(crate) max_runtime_seconds: u64,
    pub(crate) max_spend_units: u64,
}

/** One addressable node: the wrapper around one coding agent
 * Fields
    - id: String - stable logical name (editor, reviewer, ...)
    - role: String - role name (editor, reviewer, tester, or a custom one)
    - provider: String - claude, codex, copilot, gemini, or local
    - agent: Option<String> - the registered agent it stands for (identity registry), if bound
    - owner: String - person responsible
    - operations: Vec<String> - allowed operation ids
    - read_scopes: Vec<String> - repository globs it may read
    - write_scopes: Vec<String> - repository globs it may edit
    - commands: Vec<String> - exact commands it may run (suite.run)
    - subscribes: Vec<Kind> - kinds it accepts
    - parent: Option<String> - node that delegated its authority, if any
    - delegation_ceiling: Vec<String> - operations it may hand to nodes it delegates to
    - budgets: Budgets - per-run budgets
    - approval_required: Vec<String> - operations that need a person's approval first
    - expires_at: Option<u64> - Unix seconds after which it is expired
    - activation: Activation - what a queued message does while it is away
    - result_evidence: Vec<String> - evidence kinds a passing result must cite
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Node {
    pub(crate) id: String,
    pub(crate) role: String,
    pub(crate) provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    pub(crate) owner: String,
    pub(crate) operations: Vec<String>,
    #[serde(default)]
    pub(crate) read_scopes: Vec<String>,
    #[serde(default)]
    pub(crate) write_scopes: Vec<String>,
    #[serde(default)]
    pub(crate) commands: Vec<String>,
    pub(crate) subscribes: Vec<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<String>,
    #[serde(default)]
    pub(crate) delegation_ceiling: Vec<String>,
    pub(crate) budgets: Budgets,
    #[serde(default)]
    pub(crate) approval_required: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expires_at: Option<u64>,
    #[serde(default)]
    pub(crate) activation: Activation,
    #[serde(default)]
    pub(crate) result_evidence: Vec<String>,
}

impl Node {
    /** Whether the node is allowed an operation
     * Input
        - operation: &str - operation id
     * Output
        - bool
    */
    pub(crate) fn allows(&self, operation: &str) -> bool {
        self.operations.iter().any(|allowed| allowed == operation)
    }
}

/** The bound of a communication cycle (a review loop)
 * Fields
    - max_iterations: u32 - how many times the edge may carry a counted message per run
    - counts_verdict: String - the result verdict that counts as one iteration, or "*": every
      message the edge carries counts (a ring or a pipeline that loops back)
    - progress: String - what must change before the loop runs again: new_revision, or any (each
      message counts toward the bound and nothing else is required)
    - deadline_seconds: u64 - time from the run's start after which the loop stops
    - exit: String - what happens when the bound is reached (stop_run)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LoopBound {
    pub(crate) max_iterations: u32,
    pub(crate) counts_verdict: String,
    pub(crate) progress: String,
    pub(crate) deadline_seconds: u64,
    pub(crate) exit: String,
}

/** How the messages of an edge reach their recipient
 * Variants
    - Auto - delivered as soon as the recipient can take them
    - Hold - each message waits (HELD) until a person releases it ('crane message release ID')
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryMode {
    #[default]
    Auto,
    Hold,
}

impl DeliveryMode {
    /** Whether this is the default (kept out of the signed topology, so older digests hold)
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/** One directed edge: the only communication it permits
 * Fields
    - id: String - stable identifier
    - from: String - sending node
    - to: String - receiving node
    - intent: String - why the edge exists, in plain words
    - kinds: Vec<Kind> - message kinds it carries
    - condition: Option<String> - verdict a result must have to use it (None = any)
    - prerequisite: bool - the receiver waits for the sender's result before it can act
    - bound: Option<LoopBound> - the loop bound, for an edge that closes a cycle
    - delivery: DeliveryMode - auto, or hold every message for a person to release
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Edge {
    pub(crate) id: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) intent: String,
    pub(crate) kinds: Vec<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) condition: Option<String>,
    #[serde(default)]
    pub(crate) prerequisite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bound: Option<LoopBound>,
    #[serde(default, skip_serializing_if = "DeliveryMode::is_auto")]
    pub(crate) delivery: DeliveryMode,
}

impl LoopBound {
    /** Whether a message with this verdict counts as one iteration
     * Input
        - verdict: &str - the message's verdict ("" when it has none)
     * Output
        - bool
    */
    pub(crate) fn counts(&self, verdict: &str) -> bool {
        self.counts_verdict == "*" || self.counts_verdict == verdict
    }
}

/** How a join is satisfied
 * Variants
    - All - every eligible node returned the verdict
    - Any - one authorized node returned it
    - Quorum - at least N distinct eligible nodes returned it
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JoinMode {
    All,
    Any,
    Quorum,
}

/** A gate in front of a node: the results it waits for before it accepts work
 * Fields
    - id: String - stable identifier
    - node: String - the node that waits
    - mode: JoinMode - all, any, or quorum
    - from: Vec<String> - eligible nodes, or "fleet:ID"
    - quorum: Option<u32> - distinct nodes needed for a quorum
    - verdict: String - verdict each counted result must have
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Join {
    pub(crate) id: String,
    pub(crate) node: String,
    pub(crate) mode: JoinMode,
    pub(crate) from: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quorum: Option<u32>,
    pub(crate) verdict: String,
}

/** What happens to a run when a fleet member leaves or times out
 * Variants
    - Shrink - the member no longer counts; joins need the remaining members
    - FailRun - joins that need it fail and the run stops
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LeavePolicy {
    #[default]
    Shrink,
    FailRun,
}

/** A fleet: interchangeable nodes, snapshotted per run
 * Fields
    - id: String - stable identifier
    - members: Vec<String> - member nodes
    - on_leave: LeavePolicy - what a member leaving does to a run
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fleet {
    pub(crate) id: String,
    pub(crate) members: Vec<String>,
    #[serde(default)]
    pub(crate) on_leave: LeavePolicy,
}

/** Budgets shared by every message of a run and all its descendants
 * Fields
    - max_hops: u32 - messages the run may carry in total (never replenished by retries)
    - max_messages_per_thread: u32 - messages per thread
    - deadline_seconds: u64 - time from the run's start
    - max_spend_units: u64 - spend reported across all nodes
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RunLimits {
    pub(crate) max_hops: u32,
    pub(crate) max_messages_per_thread: u32,
    pub(crate) deadline_seconds: u64,
    pub(crate) max_spend_units: u64,
}

/** The signed topology of one repository's agent network
 * Fields
    - format: String - TOPOLOGY_FORMAT
    - tenant_id: String - tenant (organization or owner) every message belongs to
    - repository_id: String - repository every message belongs to
    - task_id: Option<String> - task the workflow was created for, if any
    - nodes: Vec<Node> - nodes
    - edges: Vec<Edge> - permitted communication
    - joins: Vec<Join> - gates
    - fleets: Vec<Fleet> - fleets
    - limits: RunLimits - shared run budgets
    - completes_on: Vec<String> - nodes whose passing completion finishes a run (empty: any node's,
      the rule of topologies written before this field)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Topology {
    pub(crate) format: String,
    pub(crate) tenant_id: String,
    pub(crate) repository_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_id: Option<String>,
    pub(crate) nodes: Vec<Node>,
    pub(crate) edges: Vec<Edge>,
    #[serde(default)]
    pub(crate) joins: Vec<Join>,
    #[serde(default)]
    pub(crate) fleets: Vec<Fleet>,
    pub(crate) limits: RunLimits,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) completes_on: Vec<String>,
}

impl Topology {
    /** Find a node
     * Input
        - id: &str - node id
     * Output
        - Option<&Node>
    */
    pub(crate) fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /** The edges from one node to another that carry a kind, in declaration order
     * Input
        - from: &str - sender
        - to: &str - recipient
        - kind: Kind - message kind
     * Output
        - Vec<&Edge>
    */
    pub(crate) fn edges_for(&self, from: &str, to: &str, kind: Kind) -> Vec<&Edge> {
        self.edges
            .iter()
            .filter(|edge| edge.from == from && edge.to == to && edge.kinds.contains(&kind))
            .collect()
    }

    /** The policy version: a short digest of the topology, carried by every message
     * Input
        - None (uses self)
     * Output
        - String such as "net-1a2b3c4d5e6f"
    */
    pub(crate) fn policy_version(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        let digest = crate::trust::crypto::digest_json("network/topology/v1", &value);
        format!("net-{}", &digest[..12])
    }
}

/** The versioned subject a message is about
 * Fields
    - revision: String - exact revision or worktree digest
    - artifact_ref: Option<String> - restricted reference to a patch or evidence
    - digest: Option<String> - digest of that artifact (set by the broker)
    - anchors: Vec<String> - anchor ids it concerns
    - zones: Vec<String> - zone ids
    - flows: Vec<String> - flow ids
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Subject {
    pub(crate) revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) artifact_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) anchors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) zones: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) flows: Vec<String>,
}

/** One message as the broker stores and delivers it; identities, timestamps, and delivery fields
 * are generated at the trusted boundary, never taken from the sender
 * Fields
    - schema_version: u32 - MESSAGE_SCHEMA
    - message_id: String - broker-assigned (m-N)
    - sequence: u64 - broker-wide order
    - thread_id: String - conversation
    - correlation_id: String - the run
    - causation_id: Option<String> - message that caused it
    - tenant_id: String - tenant
    - repository_id: String - repository
    - task_id: String - task
    - from: String - sender, from its transport credential
    - to: String - recipient
    - kind: Kind - kind
    - subject: Subject - what it is about
    - payload: Value - kind-specific, schema-checked, redacted
    - policy_version: String - topology version it was authorized under
    - ttl_seconds: u64 - lifetime
    - remaining_hops: u32 - hops the run has left after it
    - idempotency_key: String - stable key of the operation
    - content_digest: String - digest of what the sender asked for (idempotency check)
    - sent_at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Message {
    pub(crate) schema_version: u32,
    pub(crate) message_id: String,
    pub(crate) sequence: u64,
    pub(crate) thread_id: String,
    pub(crate) correlation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) causation_id: Option<String>,
    pub(crate) tenant_id: String,
    pub(crate) repository_id: String,
    pub(crate) task_id: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) kind: Kind,
    pub(crate) subject: Subject,
    pub(crate) payload: Value,
    pub(crate) policy_version: String,
    pub(crate) ttl_seconds: u64,
    pub(crate) remaining_hops: u32,
    pub(crate) idempotency_key: String,
    pub(crate) content_digest: String,
    pub(crate) sent_at: u64,
}

/** What one provider can actually do through its adapter
 * Fields
    - provider: &'static str - provider name
    - send: bool - the agent can send typed messages
    - poll: &'static str - how it receives (hook = at its next tool call, long_poll, none)
    - resume: &'static str - how an idle session continues (manual or automatic)
    - inspect: bool - the agent can read its inbox and threads
    - cancel: &'static str - how its work is stopped (deny_next_call or lease_revoke)
    - wake: bool - a queued message can start it (the wrapper in wake mode starts the program)
    - wake_with: &'static str - the program a wake-mode wrapper starts for this provider
    - tested: &'static str - live (exercised against the real agent), hook_payload (the real hook
      path with recorded payloads, no live agent), or process (real separate processes)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct Capabilities {
    pub(crate) provider: &'static str,
    pub(crate) send: bool,
    pub(crate) poll: &'static str,
    pub(crate) resume: &'static str,
    pub(crate) inspect: bool,
    pub(crate) cancel: &'static str,
    pub(crate) wake: bool,
    pub(crate) wake_with: &'static str,
    pub(crate) tested: &'static str,
}

/** Providers a node may name */
pub(crate) const PROVIDERS: &[&str] = &["claude", "codex", "copilot", "gemini", "local"];

/** The capability matrix of every provider
 * Input
    - None
 * Output
    - Vec<Capabilities> in PROVIDERS order
*/
pub(crate) fn capability_matrix() -> Vec<Capabilities> {
    PROVIDERS
        .iter()
        .map(|provider| capabilities(provider))
        .collect()
}

/** What one provider can do. Coding agents receive through their hooks, at their next tool call;
 * a wrapper in wake mode ('crane agent wrap NODE --wake -- PROGRAM') starts the provider's
 * headless command when work is queued, so every provider can be woken that way. The headless
 * commands are the providers' documented non-interactive modes; 'tested' says what was exercised
 * Input
    - provider: &str - provider name
 * Output
    - Capabilities (an unknown provider can do nothing)
*/
pub(crate) fn capabilities(provider: &str) -> Capabilities {
    let hooked = |name: &'static str, wake_with: &'static str| Capabilities {
        provider: name,
        send: true,
        poll: "hook",
        resume: "wake_wrapper",
        inspect: true,
        cancel: "deny_next_call",
        wake: true,
        wake_with,
        tested: "hook_payload",
    };
    match provider {
        "claude" => hooked("claude", "claude -p PROMPT"),
        "codex" => hooked("codex", "codex exec PROMPT"),
        "copilot" => hooked("copilot", "copilot -p PROMPT"),
        "gemini" => hooked("gemini", "gemini -p PROMPT"),
        "local" => Capabilities {
            provider: "local",
            send: true,
            poll: "long_poll",
            resume: "automatic",
            inspect: true,
            cancel: "lease_revoke",
            wake: true,
            wake_with: "the wrapped program",
            tested: "process",
        },
        _ => Capabilities {
            provider: "unknown",
            send: false,
            poll: "none",
            resume: "manual",
            inspect: false,
            cancel: "lease_revoke",
            wake: false,
            wake_with: "",
            tested: "none",
        },
    }
}

/** Options of the review preset
 * Fields
    - tenant_id: String - tenant
    - repository_id: String - repository
    - task_id: Option<String> - task
    - owner: String - owner of every node
    - providers: BTreeMap<String, String> - provider per role (editor, reviewer, tester)
    - write_scopes: Vec<String> - what the editor may edit
    - suite: Vec<String> - the tester's approved commands
    - max_revisions: u32 - bound of the revision loop
*/
#[derive(Debug, Clone)]
pub(crate) struct Preset {
    pub(crate) tenant_id: String,
    pub(crate) repository_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) owner: String,
    pub(crate) providers: BTreeMap<String, String>,
    pub(crate) write_scopes: Vec<String>,
    pub(crate) suite: Vec<String>,
    pub(crate) max_revisions: u32,
}

/** The three-node review workflow: editor -> reviewer -> tester, with bounded edges back to the
 * editor (a change request, a failed suite) and a gate that holds the tester until the reviewer
 * passes the current revision
 * Input
    - preset: &Preset - options
 * Output
    - Topology
*/
pub(crate) fn review_preset(preset: &Preset) -> Topology {
    let provider = |role: &str| {
        preset
            .providers
            .get(role)
            .cloned()
            .unwrap_or_else(|| "local".into())
    };
    let strings = |items: &[&str]| items.iter().map(|item| (*item).to_string()).collect();
    let budgets = Budgets {
        max_messages: 20,
        max_runtime_seconds: 900,
        max_spend_units: 0,
    };
    let everything = vec!["**".to_string()];
    let nodes = vec![
        Node {
            id: "editor".into(),
            role: "editor".into(),
            provider: provider("editor"),
            agent: None,
            owner: preset.owner.clone(),
            operations: strings(&[
                "message.send",
                "artifact.read",
                "flow.context.read",
                "inspection.request",
                "work.request",
                "work.accept",
                "work.report",
                "checkout.write",
            ]),
            read_scopes: everything.clone(),
            write_scopes: preset.write_scopes.clone(),
            commands: Vec::new(),
            subscribes: vec![
                Kind::InspectionResult,
                Kind::Completion,
                Kind::Failure,
                Kind::Progress,
                Kind::Context,
            ],
            parent: None,
            delegation_ceiling: Vec::new(),
            budgets: budgets.clone(),
            approval_required: Vec::new(),
            expires_at: None,
            activation: Activation::Hold,
            result_evidence: Vec::new(),
        },
        Node {
            id: "reviewer".into(),
            role: "reviewer".into(),
            provider: provider("reviewer"),
            agent: None,
            owner: preset.owner.clone(),
            operations: strings(&[
                "artifact.read",
                "flow.context.read",
                "work.accept",
                "work.report",
                "inspection.result",
            ]),
            read_scopes: everything.clone(),
            write_scopes: Vec::new(),
            commands: Vec::new(),
            subscribes: vec![
                Kind::InspectionRequest,
                Kind::Context,
                Kind::ChangeSummary,
                Kind::Cancellation,
            ],
            parent: None,
            delegation_ceiling: Vec::new(),
            budgets: budgets.clone(),
            approval_required: Vec::new(),
            expires_at: None,
            activation: Activation::Hold,
            result_evidence: vec!["flow_context".into()],
        },
        Node {
            id: "tester".into(),
            role: "tester".into(),
            provider: provider("tester"),
            agent: None,
            owner: preset.owner.clone(),
            operations: strings(&["artifact.read", "work.accept", "work.report", "suite.run"]),
            read_scopes: everything,
            write_scopes: Vec::new(),
            commands: preset.suite.clone(),
            subscribes: vec![
                Kind::WorkRequest,
                Kind::ChangeSummary,
                Kind::DependencyReady,
                Kind::Cancellation,
            ],
            parent: None,
            delegation_ceiling: Vec::new(),
            budgets,
            approval_required: Vec::new(),
            expires_at: None,
            activation: Activation::Hold,
            result_evidence: vec!["suite".into()],
        },
    ];
    let edges = vec![
        Edge {
            id: "e-inspect".into(),
            from: "editor".into(),
            to: "reviewer".into(),
            intent: "Ask the reviewer to inspect the exact patch".into(),
            kinds: vec![Kind::InspectionRequest, Kind::ChangeSummary, Kind::Context],
            condition: None,
            prerequisite: false,
            bound: None,
            delivery: DeliveryMode::Auto,
        },
        Edge {
            id: "e-revise".into(),
            from: "reviewer".into(),
            to: "editor".into(),
            intent: "Return the finding; a change request sends the patch back for one revision"
                .into(),
            kinds: vec![Kind::InspectionResult],
            condition: None,
            prerequisite: false,
            bound: Some(LoopBound {
                max_iterations: preset.max_revisions,
                counts_verdict: "changes_requested".into(),
                progress: "new_revision".into(),
                deadline_seconds: 3600,
                exit: "stop_run".into(),
            }),
            delivery: DeliveryMode::Auto,
        },
        Edge {
            id: "e-test".into(),
            from: "editor".into(),
            to: "tester".into(),
            intent: "Hand the approved revision to the tester".into(),
            kinds: vec![Kind::WorkRequest, Kind::ChangeSummary],
            condition: None,
            prerequisite: false,
            bound: None,
            delivery: DeliveryMode::Auto,
        },
        Edge {
            id: "e-report".into(),
            from: "tester".into(),
            to: "editor".into(),
            intent: "Report the suite's outcome; a failure sends the work back for a fix".into(),
            kinds: vec![Kind::Completion, Kind::Failure, Kind::Progress],
            condition: None,
            prerequisite: false,
            bound: Some(LoopBound {
                max_iterations: preset.max_revisions,
                counts_verdict: "fail".into(),
                progress: "new_revision".into(),
                deadline_seconds: 3600,
                exit: "stop_run".into(),
            }),
            delivery: DeliveryMode::Auto,
        },
    ];
    Topology {
        format: TOPOLOGY_FORMAT.into(),
        tenant_id: preset.tenant_id.clone(),
        repository_id: preset.repository_id.clone(),
        task_id: preset.task_id.clone(),
        nodes,
        edges,
        joins: vec![Join {
            id: "j-reviewed".into(),
            node: "tester".into(),
            mode: JoinMode::All,
            from: vec!["reviewer".into()],
            quorum: None,
            verdict: "pass".into(),
        }],
        fleets: Vec::new(),
        limits: RunLimits {
            max_hops: 24,
            max_messages_per_thread: 16,
            deadline_seconds: 4 * 3600,
            max_spend_units: 0,
        },
        completes_on: Vec::new(),
    }
}
