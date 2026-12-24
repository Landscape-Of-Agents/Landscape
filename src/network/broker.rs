// The broker: the trusted boundary of the agent network. Every call names an operation and carries
// transport credentials; the broker derives the sender from them (never from the message), re-reads
// the signed topology, decides, and persists the result in one durable store before it answers
// (runtime/network/broker.json, written atomically under a lock, so a restart loses nothing and two
// processes never interleave). It implements:
//   - send: identity, tenant scope, edge, operation, schema, size, secrets, attachments as restricted
//     references, idempotency (recipient, operation, key; reused key with other content refused),
//     run budgets that retries never replenish, bounded review loops with a progress signal, gates
//     (all / any / quorum of distinct eligible nodes), and supersession of older revisions
//   - delivery: at-least-once with receipts, bounded backoff, expiry, dead letters, backpressure,
//     WAITING_FOR_AGENT for providers that cannot be woken, and re-evaluation at delivery
//   - work: exclusive leases with fencing generations, acceptance and reply re-checked against the
//     operator state and lease, structured results verified against the assignment, and an effect
//     ledger that makes a crash after an external effect reconcile before any retry
//   - controls: pause, resume, drain, revoke (cascading to dependents, invalidating leases) and
//     reroute, plus run pause/resume/cancel, only under a signed admin proof
//   - views: agents, inbox, runs, run inspection, dead letters, and the hash-chained decision log
// Authorization (ALLOW / REQUIRE_APPROVAL / DENY / QUARANTINE / ERROR), execution (SUCCESS /
// FAILURE / PARTIAL / UNKNOWN; absent when nothing was attempted), and assessment (COMPLIANT /
// VIOLATION / SUSPICIOUS / UNRESOLVED) are recorded separately.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::model::{
    capabilities, DeliveryMode, JoinMode, Kind, LeavePolicy, LoopBound, Message, Subject, Topology,
    MESSAGE_SCHEMA,
};
use super::topology::Active;
use super::validate::{self, authorize_send, strings};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::platform::files::{write_atomic, Lock};
use crate::telemetry::model::Decision;
use crate::trust::crypto::{digest, digest_json, hex, random_bytes};

/** Format of the broker store */
pub(crate) const STORE_FORMAT: &str = "crane-network-broker/v1";

/** Deliveries after which an unacknowledged message is dead-lettered */
const MAX_ATTEMPTS: u32 = 8;

/** A node with contact in this window is connected */
const PRESENCE_WINDOW_MS: u64 = 90_000;

/** Most messages one inbox call delivers */
const MAX_BATCH: usize = 20;

/** Accepted, unfinished requests above which a node gets no more (backpressure) */
const MAX_IN_FLIGHT: usize = 8;

/** Largest attachment */
const MAX_ARTIFACT_BYTES: usize = 256 * 1024;

/** Longest lifetime a sender may ask for */
const MAX_TTL_SECONDS: u64 = 86_400;

/** Payload fields that never travel: credentials, hidden reasoning, whole transcripts */
const FORBIDDEN_FIELDS: &[&str] = &[
    "credential",
    "credentials",
    "token",
    "password",
    "secret",
    "api_key",
    "reasoning",
    "hidden_reasoning",
    "transcript",
    "chain_of_thought",
];

/** Why the broker refused a call
 * Fields
    - code: String - stable reason code
    - message: String - plain-language explanation
    - next: String - the allowed next action
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refusal {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) next: String,
}

impl Refusal {
    /** Build a refusal
     * Input
        - code: &str - reason code
        - message: impl Into<String> - explanation
        - next: impl Into<String> - next action
     * Output
        - Refusal
    */
    pub(crate) fn new(code: &str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            next: next.into(),
        }
    }
}

/** Shorthand for a broker result */
pub(crate) type Outcome = Result<Value, Refusal>;

/** Who is calling, as established by the transport
 * Variants
    - Token - a node's credential
    - Admin - a signed admin proof (public key, signed time, signature)
    - Local - a person at this machine (read-only operator views; never over the network)
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Auth {
    Token(String),
    Admin {
        public_key: String,
        signed_at: u64,
        signature: String,
    },
    Local,
}

/** Domain of admin proofs */
pub(crate) const ADMIN_DOMAIN: &str = "crane/network/admin/v1";

/** The bytes an admin proof signs: the operation, the body's digest, and the time
 * Input
    - op: &str - operation
    - body: &Value - request body
    - signed_at: u64 - Unix milliseconds
 * Output
    - String
*/
pub(crate) fn admin_message(op: &str, body: &Value, signed_at: u64) -> String {
    format!(
        "{op}\n{}\n{signed_at}",
        digest_json("network/admin-body/v1", body)
    )
}

/** Operator state of a node
 * Variants
    - Enabled - normal
    - Paused - deliberately paused: no deliveries, no new sends
    - Draining - finishes accepted work, takes no new requests
    - Revoked - credentials and leases invalid; final for this credential
    - Expired - past its expiry in the topology
*/
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Operator {
    #[default]
    Enabled,
    Paused,
    Draining,
    Revoked,
    Expired,
}

/** The wrapper instance currently hosting a node
 * Fields
    - instance: String - wrapper instance id
    - provider_session: Option<String> - provider session, when known
    - connected: bool - the wrapper reported it is running
    - at: u64 - Unix milliseconds of its last report
    - wake: bool - the wrapper starts the agent when work is queued ('crane agent wrap --wake')
    - running: Option<String> - what the wrapper is running now (program and model), if anything
    - running_since: Option<u64> - Unix milliseconds it started
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Wrapper {
    pub(crate) instance: String,
    #[serde(default)]
    pub(crate) provider_session: Option<String>,
    pub(crate) connected: bool,
    pub(crate) at: u64,
    #[serde(default)]
    pub(crate) wake: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) running: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) running_since: Option<u64>,
}

/** Runtime state of one node
 * Fields
    - operator: Operator - operator state
    - reason: Option<String> - why it was last changed
    - epoch: u64 - lease epoch; every credential issue and revocation increments it
    - credential: Option<String> - digest of the current credential
    - last_contact: Option<u64> - Unix milliseconds of its last authenticated call
    - wrapper: Option<Wrapper> - hosting wrapper
    - changed_at: u64 - Unix milliseconds of the last operator change
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NodeState {
    pub(crate) operator: Operator,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    pub(crate) epoch: u64,
    #[serde(default)]
    pub(crate) credential: Option<String>,
    #[serde(default)]
    pub(crate) last_contact: Option<u64>,
    #[serde(default)]
    pub(crate) wrapper: Option<Wrapper>,
    #[serde(default)]
    pub(crate) changed_at: u64,
}

/** Transport state of one delivery
 * Variants
    - Queued - persisted, not yet delivered
    - WaitingForAgent - persisted for a provider that cannot be woken; delivered at its next contact
    - Held - waits for a person to release it (its edge holds messages, or an operator held it)
    - Delivered - handed to the recipient, receipt not yet acknowledged (redelivered after backoff)
    - Received - the recipient acknowledged receipt
    - Accepted - the recipient leased the request
    - Completed - the request was answered, or the message was received and needs nothing more
    - Failed - the work failed
    - Expired - its time to live passed before it was handled
    - DeadLettered - it could not be delivered (attempts, revocation, policy change)
    - Cancelled - its run or delegator was cancelled or revoked
    - Superseded - a newer revision replaced it; it cannot satisfy a gate
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum DeliveryState {
    Queued,
    WaitingForAgent,
    Held,
    Delivered,
    Received,
    Accepted,
    Completed,
    Failed,
    Expired,
    DeadLettered,
    Cancelled,
    Superseded,
}

impl DeliveryState {
    /** Whether the delivery still needs something
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn is_open(self) -> bool {
        matches!(
            self,
            Self::Queued
                | Self::WaitingForAgent
                | Self::Held
                | Self::Delivered
                | Self::Received
                | Self::Accepted
        )
    }
}

/** State of the work a request asks for
 * Variants
    - Queued - not accepted yet
    - Accepted - leased by a worker
    - Running - the worker reported progress or began an effect
    - Succeeded - completed with a passing result
    - ChangesRequested - the inspection asked for a revision
    - Failed - failed
    - Cancelled - cancelled
    - Expired - expired before completion
    - Superseded - a newer revision replaced it
    - Reconcile - the lease was lost with an effect of unknown outcome; reconcile before retry
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum WorkState {
    Queued,
    Accepted,
    Running,
    Succeeded,
    ChangesRequested,
    Failed,
    Cancelled,
    Expired,
    Superseded,
    Reconcile,
}

/** An exclusive lease on a request
 * Fields
    - holder: String - node holding it
    - generation: u64 - fencing token; a reply must present the current one
    - epoch: u64 - the holder's epoch when it was granted
    - expires_at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lease {
    pub(crate) holder: String,
    pub(crate) generation: u64,
    pub(crate) epoch: u64,
    pub(crate) expires_at: u64,
}

/** State of one external effect in the effect ledger
 * Variants
    - Intended - about to be performed (recorded before it is)
    - Done - performed and confirmed
    - Unknown - the worker was lost after recording the intent; reconcile before retrying
    - NotDone - reconciled: it did not happen, so it may be retried
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum EffectState {
    Intended,
    Done,
    Unknown,
    NotDone,
}

/** One external effect of accepted work
 * Fields
    - key: String - stable effect key
    - state: EffectState - state
    - generation: u64 - lease generation that recorded it
    - evidence: Option<String> - evidence of the outcome
    - at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Effect {
    pub(crate) key: String,
    pub(crate) state: EffectState,
    pub(crate) generation: u64,
    #[serde(default)]
    pub(crate) evidence: Option<String>,
    pub(crate) at: u64,
}

/** One state change of a delivery
 * Fields
    - at: u64 - Unix milliseconds
    - state: String - the new state
    - reason: String - why
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Transition {
    pub(crate) at: u64,
    pub(crate) state: String,
    pub(crate) reason: String,
}

/** Delivery and work state of one message
 * Fields
    - state: DeliveryState - transport state
    - attempts: u32 - deliveries so far
    - next_attempt_at: u64 - Unix milliseconds of the next redelivery
    - work: Option<WorkState> - work state, for requests
    - lease: Option<Lease> - current lease, for requests
    - effects: Vec<Effect> - effect ledger
    - fetched: Vec<String> - evidence the recipient fetched through the broker
    - holder: Option<String> - the fleet member that accepted it (fleet-addressed requests)
    - reason: Option<String> - latest reason
    - result: Option<String> - the reply that answered it
    - result_of: Option<String> - the request this message answers
    - system: bool - generated by the broker
    - history: Vec<Transition> - every state change
    - edge: Option<String> - the edge that permitted it
    - held: Option<String> - why it is held: edge (the edge holds every message), edge_paused (an
      operator holds the edge), or operator (an operator held this message)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Delivery {
    pub(crate) state: DeliveryState,
    pub(crate) attempts: u32,
    pub(crate) next_attempt_at: u64,
    #[serde(default)]
    pub(crate) work: Option<WorkState>,
    #[serde(default)]
    pub(crate) lease: Option<Lease>,
    #[serde(default)]
    pub(crate) effects: Vec<Effect>,
    #[serde(default)]
    pub(crate) fetched: Vec<String>,
    #[serde(default)]
    pub(crate) holder: Option<String>,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) result: Option<String>,
    #[serde(default)]
    pub(crate) result_of: Option<String>,
    #[serde(default)]
    pub(crate) system: bool,
    #[serde(default)]
    pub(crate) history: Vec<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) edge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) held: Option<String>,
}

impl Delivery {
    /** Move to a state, recording why
     * Input
        - state: DeliveryState - new state
        - reason: &str - why
        - now: u64 - Unix milliseconds
     * Output
        - None
    */
    fn set(&mut self, state: DeliveryState, reason: &str, now: u64) {
        self.state = state;
        self.reason = Some(reason.to_string());
        self.history.push(Transition {
            at: now,
            state: format!("{state:?}"),
            reason: reason.to_string(),
        });
    }
}

/** One stored message
 * Fields
    - message: Message - the envelope
    - delivery: Delivery - its delivery
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stored {
    pub(crate) message: Message,
    pub(crate) delivery: Delivery,
}

/** State of a run
 * Variants
    - Running - dispatching
    - Paused - an operator paused dispatch
    - Completed - the final join was satisfied and the work completed
    - Failed - failed (deadline, a required member left)
    - Cancelled - cancelled by an operator
    - BudgetExhausted - a hop, spend, or loop budget ran out
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum RunState {
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
    BudgetExhausted,
}

/** One result linked to its input
 * Fields
    - message_id: String - the result message
    - request_id: String - the request it answers
    - kind: Kind - result kind
    - from: String - node that returned it
    - revision: String - input revision
    - digest: Option<String> - input artifact digest
    - verdict: String - verdict
    - attempt: u64 - lease generation it was returned under
    - decision_id: String - the decision that admitted it
    - superseded: bool - it answers an obsolete revision
    - at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) message_id: String,
    pub(crate) request_id: String,
    pub(crate) kind: Kind,
    pub(crate) from: String,
    pub(crate) revision: String,
    #[serde(default)]
    pub(crate) digest: Option<String>,
    pub(crate) verdict: String,
    pub(crate) attempt: u64,
    pub(crate) decision_id: String,
    pub(crate) superseded: bool,
    pub(crate) at: u64,
}

/** One run: a workflow instance for a task, sharing its budgets across every descendant
 * Fields
    - id: String - run id (run-N); the messages' correlation id
    - task_id: String - task
    - policy_version: String - topology version at the start
    - started_at: u64 - Unix milliseconds
    - deadline_at: u64 - Unix milliseconds
    - state: RunState - state
    - reason: Option<String> - why it last changed
    - hops_used: u32 - messages carried
    - spend_used: u64 - spend reported
    - loops: BTreeMap<String, u32> - counted iterations per bounded edge
    - revision: Option<String> - current revision
    - digest: Option<String> - current artifact digest
    - fleets: BTreeMap<String, Vec<String>> - fleet membership snapshot
    - left: Vec<String> - members that left during the run
    - evidence: Vec<Evidence> - results, linked to their inputs
    - started_by: String - node that started it
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) id: String,
    pub(crate) task_id: String,
    pub(crate) policy_version: String,
    pub(crate) started_at: u64,
    pub(crate) deadline_at: u64,
    pub(crate) state: RunState,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    pub(crate) hops_used: u32,
    #[serde(default)]
    pub(crate) spend_used: u64,
    #[serde(default)]
    pub(crate) loops: BTreeMap<String, u32>,
    #[serde(default)]
    pub(crate) revision: Option<String>,
    #[serde(default)]
    pub(crate) digest: Option<String>,
    #[serde(default)]
    pub(crate) fleets: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub(crate) left: Vec<String>,
    #[serde(default)]
    pub(crate) evidence: Vec<Evidence>,
    pub(crate) started_by: String,
}

/** A restricted artifact (a patch or evidence), exchanged by reference
 * Fields
    - reference: String - artifact id (patch-N)
    - digest: String - content digest
    - media_type: String - media type
    - bytes: usize - size
    - owner: String - node that attached it
    - readers: Vec<String> - nodes that may read it
    - run: String - run it belongs to
    - created_at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Artifact {
    pub(crate) reference: String,
    pub(crate) digest: String,
    pub(crate) media_type: String,
    pub(crate) bytes: usize,
    pub(crate) owner: String,
    pub(crate) readers: Vec<String>,
    pub(crate) run: String,
    pub(crate) created_at: u64,
}

/** One decision in the hash-chained log
 * Fields
    - id: String - decision id (d-N)
    - at: u64 - Unix milliseconds
    - node: String - node it concerns
    - operation: String - what was decided (send, deliver, accept, reply, tool.write, control, ...)
    - decision: Decision - authorization outcome
    - execution: Option<String> - SUCCESS, FAILURE, PARTIAL, or UNKNOWN; None when not attempted
    - assessment: Option<String> - COMPLIANT, VIOLATION, SUSPICIOUS, or UNRESOLVED, where assessed
    - reasons: Vec<String> - reason codes
    - explanation: String - plain-language explanation
    - run: Option<String> - run
    - message: Option<String> - message
    - policy_version: String - topology version decided under
    - previous: String - digest of the previous decision
    - digest: String - digest of this decision
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DecisionRecord {
    pub(crate) id: String,
    pub(crate) at: u64,
    pub(crate) node: String,
    pub(crate) operation: String,
    pub(crate) decision: Decision,
    #[serde(default)]
    pub(crate) execution: Option<String>,
    #[serde(default)]
    pub(crate) assessment: Option<String>,
    pub(crate) reasons: Vec<String>,
    pub(crate) explanation: String,
    #[serde(default)]
    pub(crate) run: Option<String>,
    #[serde(default)]
    pub(crate) message: Option<String>,
    pub(crate) policy_version: String,
    pub(crate) previous: String,
    pub(crate) digest: String,
}

/** The durable broker store
 * Fields
    - format: String - STORE_FORMAT
    - next_message: u64 - last message number
    - next_run: u64 - last run number
    - next_artifact: u64 - last artifact number
    - next_thread: u64 - last thread number
    - next_lease: u64 - last lease generation
    - nodes: BTreeMap<String, NodeState> - node runtime state
    - messages: BTreeMap<String, Stored> - messages by id
    - runs: BTreeMap<String, Run> - runs by id
    - artifacts: BTreeMap<String, Artifact> - artifacts by reference
    - idempotency: BTreeMap<String, (String, String)> - key -> (message id, content digest)
    - proofs: BTreeMap<String, u64> - admin proofs already used -> signed time (replay guard)
    - decisions: Vec<DecisionRecord> - decision log
    - edges: BTreeMap<String, EdgeState> - edges an operator holds
    - sessions: Vec<Session> - agent sessions an adapter started, with what they used
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Store {
    pub(crate) format: String,
    pub(crate) next_message: u64,
    pub(crate) next_run: u64,
    pub(crate) next_artifact: u64,
    pub(crate) next_thread: u64,
    pub(crate) next_lease: u64,
    pub(crate) nodes: BTreeMap<String, NodeState>,
    pub(crate) messages: BTreeMap<String, Stored>,
    pub(crate) runs: BTreeMap<String, Run>,
    pub(crate) artifacts: BTreeMap<String, Artifact>,
    pub(crate) idempotency: BTreeMap<String, (String, String)>,
    #[serde(default)]
    pub(crate) proofs: BTreeMap<String, u64>,
    pub(crate) decisions: Vec<DecisionRecord>,
    #[serde(default)]
    pub(crate) edges: BTreeMap<String, EdgeState>,
    #[serde(default)]
    pub(crate) sessions: Vec<Session>,
}

/** An operator's hold on one edge: new messages on it wait until the edge is released
 * Fields
    - held: bool - held
    - reason: Option<String> - why
    - changed_at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EdgeState {
    pub(crate) held: bool,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    pub(crate) changed_at: u64,
}

/** One agent session an adapter started, with what it used; the provider's CLI reports the usage
 * (unknown values stay None, never estimated)
 * Fields
    - id: String - s-N
    - node: String - node
    - provider: String - provider
    - model: Option<String> - model the adapter asked for
    - started_at: u64 - Unix milliseconds
    - ended_at: u64 - Unix milliseconds
    - exit_code: Option<i32> - the program's exit code
    - input_tokens: Option<u64> - input tokens
    - output_tokens: Option<u64> - output tokens
    - cost_usd: Option<f64> - cost the provider reported
    - source: String - where the usage came from (claude-json, codex-jsonl, gemini-json, reported, none)
    - runs: Vec<String> - runs the node acted in during the session
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) node: String,
    pub(crate) provider: String,
    #[serde(default)]
    pub(crate) model: Option<String>,
    pub(crate) started_at: u64,
    pub(crate) ended_at: u64,
    #[serde(default)]
    pub(crate) exit_code: Option<i32>,
    #[serde(default)]
    pub(crate) input_tokens: Option<u64>,
    #[serde(default)]
    pub(crate) output_tokens: Option<u64>,
    #[serde(default)]
    pub(crate) cost_usd: Option<f64>,
    #[serde(default)]
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) runs: Vec<String>,
}

impl Eq for Session {}

impl Store {
    /** Messages in broker order
     * Input
        - None (uses self)
     * Output
        - Vec<&Stored>
    */
    pub(crate) fn ordered(&self) -> Vec<&Stored> {
        let mut items = self.messages.values().collect::<Vec<_>>();
        items.sort_by_key(|stored| stored.message.sequence);
        items
    }

    /** Append a decision to the hash-chained log
     * Input
        - record: DecisionRecord - the decision (id, previous, and digest are filled in)
     * Output
        - String the decision id
    */
    pub(crate) fn decide(&mut self, mut record: DecisionRecord) -> String {
        record.id = format!("d-{}", self.decisions.len() + 1);
        record.previous = self
            .decisions
            .last()
            .map(|last| last.digest.clone())
            .unwrap_or_default();
        record.digest = String::new();
        let value = serde_json::to_value(&record).unwrap_or(Value::Null);
        record.digest = digest_json("network/decision/v1", &value);
        let id = record.id.clone();
        self.decisions.push(record);
        id
    }

    /** Check the decision log's hash chain
     * Input
        - None (uses self)
     * Output
        - Result<(), String> the first broken link
    */
    pub(crate) fn verify_chain(&self) -> Result<(), String> {
        let mut previous = String::new();
        for record in &self.decisions {
            let mut copy = record.clone();
            copy.digest = String::new();
            let value = serde_json::to_value(&copy).unwrap_or(Value::Null);
            if record.previous != previous
                || record.digest != digest_json("network/decision/v1", &value)
            {
                return Err(format!("decision {} does not match the chain", record.id));
            }
            previous = record.digest.clone();
        }
        Ok(())
    }
}

/** A decision record with the fields the log fills in left empty
 * Input
    - node: &str - node
    - operation: &str - operation
    - decision: Decision - authorization outcome
    - reasons: Vec<String> - codes
    - explanation: String - explanation
    - policy_version: &str - topology version
    - now: u64 - Unix milliseconds
 * Output
    - DecisionRecord
*/
pub(crate) fn record(
    node: &str,
    operation: &str,
    decision: Decision,
    reasons: Vec<String>,
    explanation: String,
    policy_version: &str,
    now: u64,
) -> DecisionRecord {
    DecisionRecord {
        id: String::new(),
        at: now,
        node: node.into(),
        operation: operation.into(),
        decision,
        execution: None,
        assessment: None,
        reasons,
        explanation,
        run: None,
        message: None,
        policy_version: policy_version.into(),
        previous: String::new(),
        digest: String::new(),
    }
}

/** The directory of a repository's broker store
 * Input
    - workspace: &Workspace - repository
 * Output
    - Result<PathBuf, String>
*/
pub(crate) fn directory(workspace: &Workspace) -> Result<PathBuf, String> {
    Ok(workspace.trust()?.runtime().join("network"))
}

/** Run a closure on the store under its lock, then write the store back atomically; the store
 * is written even when the closure refuses, so refusals stay in the decision log
 * Input
    - dir: &Path - store directory
    - work: impl FnOnce(&mut Store) -> Outcome - the operation
 * Output
    - Result<Outcome, String> an outer error when the store cannot be read or written
*/
pub(crate) fn with_store(
    dir: &Path,
    work: impl FnOnce(&mut Store) -> Outcome,
) -> Result<Outcome, String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("could not create {}: {error}", dir.display()))?;
    let _lock = Lock::acquire(&dir.join("broker.lock"))?;
    let path = dir.join("broker.json");
    let mut store: Store = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| {
            format!("the broker store {} is malformed ({error})", path.display())
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Store {
            format: STORE_FORMAT.into(),
            ..Store::default()
        },
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    if store.format != STORE_FORMAT {
        return Err(format!(
            "the broker store has format '{}', expected '{STORE_FORMAT}'",
            store.format
        ));
    }
    let outcome = work(&mut store);
    let text = serde_json::to_string_pretty(&store).map_err(|error| error.to_string())? + "\n";
    write_atomic(&path, text.as_bytes())?;
    Ok(outcome)
}

/** Read the store without changing it
 * Input
    - dir: &Path - store directory
 * Output
    - Result<Store, String> an empty store when none exists
*/
pub(crate) fn read_store(dir: &Path) -> Result<Store, String> {
    match std::fs::read_to_string(dir.join("broker.json")) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| format!("the broker store is malformed ({error})")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store {
            format: STORE_FORMAT.into(),
            ..Store::default()
        }),
        Err(error) => Err(error.to_string()),
    }
}

/** The broker of one repository: its signed topology and store
 * Fields
    - workspace: Workspace - repository
    - state: State - governance state (verified)
    - active: Option<Active> - active topology
    - dir: PathBuf - store directory
*/
pub(crate) struct Broker {
    pub(crate) workspace: Workspace,
    pub(crate) state: State,
    pub(crate) active: Option<Active>,
    pub(crate) dir: PathBuf,
}

impl Broker {
    /** Open the broker of a repository; fails closed when the signed state does not verify
     * Input
        - workspace: &Workspace - repository
     * Output
        - Result<Broker, String>
    */
    pub(crate) fn open(workspace: &Workspace) -> Result<Self, String> {
        let state = State::load(workspace)?;
        crate::anchor::context::verified(workspace, &state).map_err(|error| {
            error.replace(
                "no reviewed meaning is served",
                "the agent network is closed",
            )
        })?;
        let active = super::topology::active(&state)?;
        Ok(Self {
            workspace: workspace.clone(),
            dir: directory(workspace)?,
            state,
            active,
        })
    }

    /** Handle one call: the single entry point of the versioned domain contract
     * Input
        - op: &str - operation
        - auth: &Auth - credentials established by the transport
        - body: &Value - request body
        - now: u64 - Unix milliseconds
     * Output
        - Result<Outcome, String> an outer error only when the store is unusable
    */
    pub(crate) fn handle(
        &self,
        op: &str,
        auth: &Auth,
        body: &Value,
        now: u64,
    ) -> Result<Outcome, String> {
        let Some(active) = &self.active else {
            return Ok(Err(Refusal::new(
                "NETWORK_NOT_ENABLED",
                "this repository has not enabled the agent network",
                "create a draft with 'crane network init --preset review' and have an admin approve it",
            )));
        };
        let topology = &active.topology;
        let policy = active.policy_version.as_str();
        let signers = crate::governance::admins::signers(&self.state);
        with_store(&self.dir, |store| {
            sweep(store, topology, now);
            match auth {
                Auth::Token(token) => {
                    let node = authenticate(store, topology, token, now)?;
                    node_op(self, store, topology, policy, &node, op, body, now)
                }
                Auth::Admin {
                    public_key,
                    signed_at,
                    signature,
                } => {
                    if !signers.contains(public_key) {
                        return Err(Refusal::new(
                            "NOT_AN_ADMIN",
                            "the proof is not signed by an admin of this repository",
                            "ask the owner to run 'crane admin add KEY NAME'",
                        ));
                    }
                    if now.abs_diff(*signed_at) > 300_000 {
                        return Err(Refusal::new(
                            "PROOF_EXPIRED",
                            "the admin proof is older than 5 minutes",
                            "sign the request again",
                        ));
                    }
                    crate::trust::crypto::verify_signature(
                        public_key,
                        ADMIN_DOMAIN,
                        admin_message(op, body, *signed_at).as_bytes(),
                        signature,
                    )
                    .map_err(|error| {
                        Refusal::new(
                            "PROOF_INVALID",
                            format!("the admin proof does not verify: {error}"),
                            "sign the request again",
                        )
                    })?;
                    store.proofs.retain(|_, at| now.abs_diff(*at) <= 600_000);
                    if store.proofs.insert(signature.clone(), *signed_at).is_some() {
                        return Err(Refusal::new(
                            "PROOF_REPLAYED",
                            "this admin proof was already used",
                            "sign the request again",
                        ));
                    }
                    match op {
                        "credential" => issue_credential(store, topology, policy, body, now),
                        "control" => control(store, topology, policy, body, now),
                        "run_control" => run_control(store, policy, body, now),
                        "delivery" => delivery_control(store, topology, policy, body, now),
                        _ => operator_view(store, topology, op, body, now),
                    }
                }
                Auth::Local => match op {
                    "credential" | "control" | "run_control" | "delivery" => Err(Refusal::new(
                        "ADMIN_PROOF_REQUIRED",
                        "administrative controls need a signed admin proof, separate from viewing",
                        "run the command as a person with an admin key",
                    )),
                    _ => operator_view(store, topology, op, body, now),
                },
            }
        })
    }
}

/** Expire nodes, messages, leases, and runs whose time has passed
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - now: u64 - Unix milliseconds
 * Output
    - None
*/
pub(crate) fn sweep(store: &mut Store, topology: &Topology, now: u64) {
    for node in &topology.nodes {
        let state = store.nodes.entry(node.id.clone()).or_default();
        if node.expires_at.is_some_and(|expires| expires * 1000 <= now)
            && !matches!(state.operator, Operator::Expired | Operator::Revoked)
        {
            state.operator = Operator::Expired;
            state.reason = Some("NODE_EXPIRED".into());
            state.changed_at = now;
        }
    }
    let mut expired_runs = Vec::new();
    for run in store.runs.values_mut() {
        if run.state == RunState::Running && now > run.deadline_at {
            run.state = RunState::Failed;
            run.reason = Some("RUN_DEADLINE_PASSED".into());
            expired_runs.push(run.id.clone());
        }
    }
    for stored in store.messages.values_mut() {
        let message = &stored.message;
        let delivery = &mut stored.delivery;
        let lapsed = now > message.sent_at + message.ttl_seconds * 1000;
        match delivery.state {
            DeliveryState::Queued
            | DeliveryState::WaitingForAgent
            | DeliveryState::Held
            | DeliveryState::Delivered
            | DeliveryState::Received
                if lapsed =>
            {
                delivery.set(DeliveryState::Expired, "TTL_EXPIRED", now);
                if delivery.work.is_some() {
                    delivery.work = Some(WorkState::Expired);
                }
            }
            DeliveryState::Delivered
                if delivery.attempts >= MAX_ATTEMPTS && now >= delivery.next_attempt_at =>
            {
                delivery.set(DeliveryState::DeadLettered, "MAX_ATTEMPTS", now);
            }
            DeliveryState::Accepted => {
                let lost = delivery
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.expires_at <= now);
                if lost {
                    lose_lease(delivery, "LEASE_EXPIRED", now);
                }
            }
            _ => {}
        }
        if expired_runs.contains(&message.correlation_id) && delivery.state.is_open() {
            delivery.set(DeliveryState::Cancelled, "RUN_DEADLINE_PASSED", now);
        }
    }
}

/** A lease is gone (expired, revoked, or cancelled): the request goes back to its recipient, and
 * effects whose outcome is unknown must be reconciled before any retry
 * Input
    - delivery: &mut Delivery - delivery
    - reason: &str - why
    - now: u64 - Unix milliseconds
 * Output
    - None
*/
fn lose_lease(delivery: &mut Delivery, reason: &str, now: u64) {
    delivery.lease = None;
    delivery.holder = None;
    let mut unknown = false;
    for effect in &mut delivery.effects {
        if effect.state == EffectState::Intended {
            effect.state = EffectState::Unknown;
            unknown = true;
        }
    }
    delivery.work = Some(if unknown {
        WorkState::Reconcile
    } else {
        WorkState::Queued
    });
    delivery.set(DeliveryState::Received, reason, now);
}

/** Establish the node behind a credential
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - token: &str - credential ("cnt.NODE.SECRET")
    - now: u64 - Unix milliseconds
 * Output
    - Result<String, Refusal> the node id
*/
fn authenticate(
    store: &mut Store,
    topology: &Topology,
    token: &str,
    now: u64,
) -> Result<String, Refusal> {
    let refused = || {
        Refusal::new(
            "UNAUTHENTICATED",
            "the credential is unknown, revoked, or replaced",
            "ask an admin to issue a credential with 'crane agent credential NODE'",
        )
    };
    let mut parts = token.splitn(3, '.');
    let (Some("cnt"), Some(node), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(refused());
    };
    if topology.node(node).is_none() {
        return Err(refused());
    }
    let state = store.nodes.entry(node.to_string()).or_default();
    if state.credential.as_deref() != Some(credential_digest(token).as_str()) {
        return Err(refused());
    }
    match state.operator {
        Operator::Revoked => Err(Refusal::new(
            "NODE_REVOKED",
            format!("node '{node}' is revoked"),
            "an admin may reinstate it with a new credential",
        )),
        Operator::Expired => Err(Refusal::new(
            "NODE_EXPIRED",
            format!("node '{node}' has expired"),
            "ask the owner to renew it in the topology",
        )),
        _ => {
            state.last_contact = Some(now);
            Ok(node.to_string())
        }
    }
}

/** Digest of a credential, as stored
 * Input
    - token: &str - credential
 * Output
    - String
*/
pub(crate) fn credential_digest(token: &str) -> String {
    digest("network/credential/v1", &[token.as_bytes()])
}

/** Presence of a node: online (connected with accepted work), idle (connected, no work),
 * disconnected (seen before, not now), or unknown (never seen)
 * Input
    - store: &Store - store
    - node: &str - node
    - now: u64 - Unix milliseconds
 * Output
    - &'static str
*/
pub(crate) fn presence(store: &Store, node: &str, now: u64) -> &'static str {
    let Some(state) = store.nodes.get(node) else {
        return "unknown";
    };
    let wrapper_up = state.wrapper.as_ref().is_some_and(|wrapper| {
        wrapper.connected && now.saturating_sub(wrapper.at) <= PRESENCE_WINDOW_MS
    });
    let contact = state
        .last_contact
        .is_some_and(|at| now.saturating_sub(at) <= PRESENCE_WINDOW_MS);
    if wrapper_up || contact {
        let busy = store.messages.values().any(|stored| {
            stored.delivery.state == DeliveryState::Accepted
                && stored
                    .delivery
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.holder == node)
        });
        if busy {
            "online"
        } else {
            "idle"
        }
    } else if state.last_contact.is_some() || state.wrapper.is_some() {
        "disconnected"
    } else {
        "unknown"
    }
}

/** Whether a message is addressed to a node, directly or through a fleet it belongs to
 * Input
    - stored: &Stored - message
    - run: Option<&Run> - its run (fleet snapshot)
    - node: &str - node
 * Output
    - bool
*/
fn addressed_to(stored: &Stored, run: Option<&Run>, node: &str) -> bool {
    let to = &stored.message.to;
    if to == node {
        return true;
    }
    let Some(fleet) = to.strip_prefix("fleet:") else {
        return false;
    };
    let members = run.and_then(|run| run.fleets.get(fleet));
    let member = members.is_some_and(|members| members.iter().any(|member| member == node));
    member
        && match &stored.delivery.holder {
            Some(holder) => holder == node,
            None => true,
        }
}

/** Route a node's call
 * Input
    - broker: &Broker - broker
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - authenticated node
    - op: &str - operation
    - body: &Value - body
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
#[allow(clippy::too_many_arguments)]
fn node_op(
    broker: &Broker,
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    op: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    match op {
        "send" => send(store, &broker.dir, topology, policy, node, body, now),
        "inbox" => inbox(store, topology, policy, node, body, now),
        "ack" => ack(store, node, body, now),
        "accept" => accept(store, topology, policy, node, body, now),
        "reply" => reply(store, topology, policy, node, body, now),
        "artifact" => artifact(broker, store, topology, policy, node, body, now),
        "context" => flow_context(broker, store, topology, policy, node, body, now),
        "effect" => effect(store, policy, node, body, now),
        "heartbeat" => heartbeat(store, node, body, now),
        "status" => Ok(node_status(store, topology, node, now)),
        "usage" => Ok(record_usage(store, topology, node, body, now)),
        other => Err(Refusal::new(
            "UNKNOWN_OPERATION",
            format!("'{other}' is not an operation a node can call"),
            "use send, inbox, ack, accept, reply, artifact, context, effect, heartbeat, status, or usage",
        )),
    }
}

/** Refuse and record the refusal in the decision log
 * Input
    - store: &mut Store - store
    - node: &str - node
    - operation: &str - operation
    - refusal: Refusal - the refusal
    - policy: &str - policy version
    - run: Option<String> - run
    - now: u64 - Unix milliseconds
 * Output
    - Outcome (always the refusal)
*/
fn refuse(
    store: &mut Store,
    node: &str,
    operation: &str,
    refusal: Refusal,
    policy: &str,
    run: Option<String>,
    now: u64,
) -> Outcome {
    let mut decision = record(
        node,
        operation,
        Decision::Deny,
        vec![refusal.code.clone()],
        refusal.message.clone(),
        policy,
        now,
    );
    decision.run = run;
    store.decide(decision);
    Err(refusal)
}

/** Validate a payload against its kind's schema, size, and secret rules
 * Input
    - kind: Kind - kind
    - payload: &Value - payload
 * Output
    - Result<(), Refusal>
*/
fn check_payload(kind: Kind, payload: &Value) -> Result<(), Refusal> {
    let Some(object) = payload.as_object() else {
        return Err(Refusal::new(
            "SCHEMA_INVALID",
            "the payload must be a JSON object",
            "send an object",
        ));
    };
    for key in object.keys() {
        if FORBIDDEN_FIELDS.contains(&key.to_ascii_lowercase().as_str()) {
            return Err(Refusal::new(
                "FORBIDDEN_FIELD",
                format!("payload field '{key}' is never transmitted (credentials, hidden reasoning, and transcripts stay with their agent)"),
                "remove the field",
            ));
        }
    }
    let text = serde_json::to_string(payload).unwrap_or_default();
    let limits = kind.limits();
    if text.len() > limits.max_payload_bytes {
        return Err(Refusal::new(
            "PAYLOAD_TOO_LARGE",
            format!(
                "a {} payload may be {} bytes; this one is {}",
                kind.name(),
                limits.max_payload_bytes,
                text.len()
            ),
            "send a restricted reference (an attachment) instead of inline content",
        ));
    }
    if crate::telemetry::redact::redact(&text).1 > 0 {
        return Err(Refusal::new(
            "UNSAFE_PAYLOAD",
            "the payload looks like it holds a secret",
            "remove the secret; credentials never travel in messages",
        ));
    }
    let text_field = |name: &str, max: usize| -> Result<(), Refusal> {
        match &payload[name] {
            Value::Null => Ok(()),
            Value::String(value) if value.chars().count() <= max => Ok(()),
            _ => Err(Refusal::new(
                "SCHEMA_INVALID",
                format!("'{name}' must be text of at most {max} characters"),
                "fix the field",
            )),
        }
    };
    match kind {
        Kind::InspectionRequest => {
            text_field("question", 500)?;
            if !payload["due_at"].is_null() && !payload["due_at"].is_u64() {
                return Err(Refusal::new(
                    "SCHEMA_INVALID",
                    "'due_at' must be Unix seconds",
                    "fix the field",
                ));
            }
        }
        Kind::WorkRequest | Kind::ChangeSummary | Kind::ApprovalRequest => {
            text_field("summary", 1000)?
        }
        Kind::Progress => {
            text_field("note", 500)?;
            if payload["percent"]
                .as_u64()
                .is_some_and(|percent| percent > 100)
            {
                return Err(Refusal::new(
                    "SCHEMA_INVALID",
                    "'percent' must be 0-100",
                    "fix the field",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/** Store an attachment as a restricted artifact after checking it is safe text
 * Input
    - store: &mut Store - store
    - dir: &Path - store directory
    - attachment: &Value - {name, media_type, content}
    - owner: &str - sending node
    - run: &str - run
    - now: u64 - Unix milliseconds
 * Output
    - Result<Artifact, Refusal>
*/
fn attach(
    store: &mut Store,
    dir: &Path,
    attachment: &Value,
    owner: &str,
    run: &str,
    now: u64,
) -> Result<Artifact, Refusal> {
    let unsafe_ = |message: String| {
        Refusal::new(
            "UNSAFE_ATTACHMENT",
            message,
            "attach a plain-text diff, text, or JSON without secrets",
        )
    };
    let name = attachment["name"].as_str().unwrap_or("attachment");
    if name.is_empty() || name.len() > 100 || name.contains(['/', '\\']) || name.contains("..") {
        return Err(unsafe_(format!(
            "attachment name '{name}' is not a plain file name"
        )));
    }
    let media_type = attachment["media_type"].as_str().unwrap_or("");
    if !["text/x-diff", "text/plain", "application/json"].contains(&media_type) {
        return Err(unsafe_(format!(
            "media type '{media_type}' is not accepted (text/x-diff, text/plain, application/json)"
        )));
    }
    let content = attachment["content"].as_str().unwrap_or("");
    if content.is_empty() || content.len() > MAX_ARTIFACT_BYTES {
        return Err(unsafe_(format!(
            "an attachment must hold 1 to {MAX_ARTIFACT_BYTES} bytes"
        )));
    }
    if !crate::platform::files::is_text(content.as_bytes()) || content.contains('\0') {
        return Err(unsafe_("the attachment is not text".into()));
    }
    if media_type == "text/x-diff"
        && !(content.contains("@@")
            && (content.contains("\n+++ ")
                || content.starts_with("+++ ")
                || content.contains("diff --git")))
    {
        return Err(unsafe_("the attachment is not a unified diff".into()));
    }
    if media_type == "application/json" && serde_json::from_str::<Value>(content).is_err() {
        return Err(unsafe_("the attachment is not valid JSON".into()));
    }
    if crate::telemetry::redact::redact(content).1 > 0 {
        return Err(unsafe_(
            "the attachment looks like it holds a secret".into(),
        ));
    }
    store.next_artifact += 1;
    let reference = format!("patch-{}", store.next_artifact);
    let artifacts = dir.join("artifacts");
    std::fs::create_dir_all(&artifacts)
        .map_err(|error| Refusal::new("STORE_ERROR", error.to_string(), "retry"))?;
    write_atomic(
        &artifacts.join(format!("{reference}.txt")),
        content.as_bytes(),
    )
    .map_err(|error| Refusal::new("STORE_ERROR", error, "retry"))?;
    let artifact = Artifact {
        reference: reference.clone(),
        digest: digest("network/artifact/v1", &[content.as_bytes()]),
        media_type: media_type.into(),
        bytes: content.len(),
        owner: owner.into(),
        readers: vec![owner.into()],
        run: run.into(),
        created_at: now,
    };
    store.artifacts.insert(reference, artifact.clone());
    Ok(artifact)
}

/** The nodes a recipient address stands for in a run (a node, or a fleet's snapshot)
 * Input
    - topology: &Topology - topology
    - run: Option<&Run> - run (fleet snapshot)
    - to: &str - recipient address
 * Output
    - Vec<String>
*/
fn recipients(topology: &Topology, run: Option<&Run>, to: &str) -> Vec<String> {
    match to.strip_prefix("fleet:") {
        Some(fleet) => run
            .and_then(|run| run.fleets.get(fleet).cloned())
            .or_else(|| {
                topology
                    .fleets
                    .iter()
                    .find(|item| item.id == fleet)
                    .map(|item| item.members.clone())
            })
            .unwrap_or_default(),
        None => vec![to.to_string()],
    }
}

/** Decide a send against the topology, for a node or a fleet address (every current member must be
 * a permitted recipient)
 * Input
    - topology: &Topology - topology
    - run: Option<&Run> - run
    - from: &str - sender
    - to: &str - address
    - kind: Kind - kind
    - payload: &Value - payload
    - now: u64 - Unix milliseconds
 * Output
    - validate::SendDecision
*/
fn decide_send(
    topology: &Topology,
    run: Option<&Run>,
    from: &str,
    to: &str,
    kind: Kind,
    payload: &Value,
    now: u64,
) -> validate::SendDecision {
    if to.starts_with("fleet:") {
        let members = recipients(topology, run, to);
        let edges = topology
            .edges
            .iter()
            .filter(|edge| edge.from == from && edge.to == to && edge.kinds.contains(&kind))
            .collect::<Vec<_>>();
        if edges.is_empty() || members.is_empty() {
            return validate::SendDecision {
                decision: Decision::Deny,
                edge: None,
                reasons: vec![validate::Reason {
                    code: "NO_EDGE".into(),
                    message: format!("no edge from '{from}' to '{to}' carries {}", kind.name()),
                }],
                next: "send along a declared edge".into(),
            };
        }
        // Each member must be a recipient the sender could reach directly under the same edge
        let mut synthetic = topology.clone();
        for member in &members {
            for edge in &edges {
                let mut copy = (*edge).clone();
                copy.to = member.clone();
                synthetic.edges.push(copy);
            }
            let decision = authorize_send(&synthetic, from, member, kind, payload, now / 1000);
            if decision.decision != Decision::Allow {
                return decision;
            }
        }
        return validate::SendDecision {
            decision: Decision::Allow,
            edge: Some(edges[0].id.clone()),
            reasons: vec![validate::Reason {
                code: "EDGE_PERMITS".into(),
                message: format!(
                    "edge '{}' permits {} to fleet {to}",
                    edges[0].id,
                    kind.name()
                ),
            }],
            next: String::new(),
        };
    }
    authorize_send(topology, from, to, kind, payload, now / 1000)
}

/** The gate status of one join in a run
 * Input
    - topology: &Topology - topology
    - run: &Run - run
    - join: &super::model::Join - join
 * Output
    - Value {join, node, mode, needed, counted, missing, duplicates, satisfied, unsatisfiable, revision}
*/
fn gate(topology: &Topology, run: &Run, join: &super::model::Join) -> Value {
    let mut pool = BTreeSet::new();
    for source in &join.from {
        match source.strip_prefix("fleet:") {
            Some(fleet) => pool.extend(run.fleets.get(fleet).cloned().unwrap_or_default()),
            None => {
                pool.insert(source.clone());
            }
        }
    }
    let mut policy_shrinks = true;
    for source in &join.from {
        if let Some(fleet) = source.strip_prefix("fleet:") {
            if topology
                .fleets
                .iter()
                .any(|item| item.id == fleet && item.on_leave == LeavePolicy::FailRun)
            {
                policy_shrinks = false;
            }
        }
    }
    let left = pool
        .iter()
        .filter(|member| run.left.contains(member))
        .cloned()
        .collect::<Vec<_>>();
    let eligible = pool
        .iter()
        .filter(|member| !run.left.contains(member))
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut counted = BTreeSet::new();
    let mut duplicates = Vec::new();
    // A run an inspection started is about one revision; a run of work requests (pipelines,
    // fan-outs) has none, and counts each source's results whatever revision they name
    for evidence in run.evidence.iter().filter(|evidence| {
        !evidence.superseded
            && evidence.verdict == join.verdict
            && run
                .revision
                .as_ref()
                .is_none_or(|revision| &evidence.revision == revision)
    }) {
        if eligible.contains(&evidence.from) && !counted.insert(evidence.from.clone()) {
            duplicates.push(evidence.from.clone());
        }
    }
    let needed = match join.mode {
        JoinMode::All => eligible.len(),
        JoinMode::Any => 1,
        JoinMode::Quorum => join.quorum.unwrap_or(1) as usize,
    };
    let unsatisfiable =
        (!left.is_empty() && !policy_shrinks) || needed > eligible.len() || needed == 0;
    json!({
        "join": join.id, "node": join.node, "mode": join.mode, "verdict": join.verdict,
        "needed": needed, "counted": counted, "missing": eligible.difference(&counted).cloned().collect::<Vec<_>>(),
        "duplicates": duplicates, "left": left, "revision": run.revision,
        "satisfied": !unsatisfiable && counted.len() >= needed && needed > 0,
        "unsatisfiable": unsatisfiable,
    })
}

/** Send a new message from a node
 * Input
    - store: &mut Store - store
    - dir: &Path - store directory (attachments)
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - sender (authenticated)
    - body: &Value - the request
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {message, duplicate, reasons}
*/
#[allow(clippy::too_many_arguments)]
fn send(
    store: &mut Store,
    dir: &Path,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let correlation = body["correlation_id"].as_str().map(str::to_string);
    let refused = |store: &mut Store, refusal: Refusal| {
        refuse(
            store,
            node,
            "send",
            refusal,
            policy,
            correlation.clone(),
            now,
        )
    };
    let mut notes = Vec::new();
    // Identity and permission claims inside the message are ignored; the sender is the credential
    if body["from"].as_str().is_some_and(|claimed| claimed != node) {
        notes.push(format!(
            "CLAIM_IGNORED: the message claimed to be from '{}'; it was sent by '{node}'",
            body["from"].as_str().unwrap_or_default()
        ));
    }
    for field in ["policy_version", "permissions", "grant_admin", "authority"] {
        if !body[field].is_null() {
            notes.push(format!(
                "CLAIM_IGNORED: '{field}' in a message grants nothing"
            ));
        }
    }
    for (field, expected) in [
        ("tenant_id", &topology.tenant_id),
        ("repository_id", &topology.repository_id),
    ] {
        if body[field]
            .as_str()
            .is_some_and(|claimed| claimed != expected)
        {
            return refused(
                store,
                Refusal::new(
                    "CROSS_TENANT",
                    format!(
                        "the message names {field} '{}', but this network belongs to '{expected}'",
                        body[field].as_str().unwrap_or_default()
                    ),
                    "address a node of this tenant and repository",
                ),
            );
        }
    }
    let to = body["to"].as_str().unwrap_or_default().to_string();
    if to.contains('/') {
        return refused(
            store,
            Refusal::new(
                "CROSS_TENANT",
                format!(
                    "'{to}' addresses another tenant or repository; delivery stays inside '{}/{}'",
                    topology.tenant_id, topology.repository_id
                ),
                "address a node of this network",
            ),
        );
    }
    let kind = match Kind::parse(body["kind"].as_str().unwrap_or_default()) {
        Ok(kind) => kind,
        Err(error) => {
            return refused(
                store,
                Refusal::new(
                    "UNKNOWN_KIND",
                    error.trim_start_matches("UNKNOWN_KIND: ").to_string(),
                    "use a message kind",
                ),
            )
        }
    };
    if kind.is_result() && !matches!(kind, Kind::Failure) && body["reply_to"].is_null() {
        // results answer a request through 'reply', which checks the lease and the assignment
        return refused(
            store,
            Refusal::new(
                "USE_REPLY",
                format!("{} answers a request; send it with 'reply'", kind.name()),
                "reply to the request you accepted",
            ),
        );
    }
    match store.nodes.get(node).map(|state| state.operator) {
        Some(Operator::Paused) => {
            return refused(
                store,
                Refusal::new(
                    "NODE_PAUSED",
                    format!("node '{node}' is paused by an operator"),
                    "wait for an operator to resume it",
                ),
            )
        }
        Some(Operator::Draining) if kind.is_request() => {
            return refused(
                store,
                Refusal::new(
                    "NODE_DRAINING",
                    format!(
                    "node '{node}' is draining: it finishes accepted work but starts nothing new"
                ),
                    "finish accepted work",
                ),
            )
        }
        _ => {}
    }
    let payload = if body["payload"].is_null() {
        json!({})
    } else {
        body["payload"].clone()
    };
    if let Err(refusal) = check_payload(kind, &payload) {
        return refused(store, refusal);
    }
    let key = body["idempotency_key"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if key.is_empty() || key.len() > 200 {
        return refused(
            store,
            Refusal::new(
                "IDEMPOTENCY_KEY_REQUIRED",
                "every send needs a stable idempotency key of at most 200 characters",
                "send again with --key",
            ),
        );
    }
    let subject_in = &body["subject"];
    let attachment = &body["attachment"];
    let content_digest = digest_json(
        "network/send/v1",
        &json!({"to": to, "kind": kind, "subject": subject_in, "payload": payload, "attachment": attachment}),
    );
    let idempotency = format!("{to}|{}|{key}", kind.operation());
    if let Some((existing, digest)) = store.idempotency.get(&idempotency).cloned() {
        if digest != content_digest {
            return refused(
                store,
                Refusal::new(
                    "IDEMPOTENCY_CONFLICT",
                    format!(
                        "key '{key}' was already used for different content (message {existing})"
                    ),
                    "use a new key for new content",
                ),
            );
        }
        let stored = store.messages.get(&existing).cloned();
        return Ok(
            json!({"duplicate": true, "message": stored.as_ref().map(|stored| &stored.message), "state": stored.map(|stored| stored.delivery.state), "reasons": ["DUPLICATE_SEND"], "notes": notes}),
        );
    }
    // The run: an existing one, or a new one started by a request
    let run_id = match &correlation {
        Some(id) => {
            let Some(run) = store.runs.get(id) else {
                return refused(
                    store,
                    Refusal::new(
                        "UNKNOWN_RUN",
                        format!("run '{id}' does not exist"),
                        "start a run with a request, without --run",
                    ),
                );
            };
            match run.state {
                RunState::Running => {}
                RunState::Paused => {
                    return refused(
                        store,
                        Refusal::new(
                            "RUN_PAUSED",
                            format!("run '{id}' is paused by an operator"),
                            "wait for 'crane run resume'",
                        ),
                    )
                }
                other => {
                    return refused(
                        store,
                        Refusal::new(
                            "RUN_CLOSED",
                            format!("run '{id}' is {other:?}"),
                            "start a new run",
                        ),
                    )
                }
            }
            id.clone()
        }
        None => {
            if !kind.is_request() {
                return refused(
                    store,
                    Refusal::new(
                        "NO_RUN",
                        format!("{} must belong to a run; name it with --run", kind.name()),
                        "send a request to start a run",
                    ),
                );
            }
            String::new()
        }
    };
    let run = (!run_id.is_empty())
        .then(|| store.runs.get(&run_id).cloned())
        .flatten();
    let decision = decide_send(topology, run.as_ref(), node, &to, kind, &payload, now);
    if decision.decision != Decision::Allow {
        let reason = decision
            .reasons
            .last()
            .cloned()
            .unwrap_or(validate::Reason {
                code: "DENIED".into(),
                message: "denied".into(),
            });
        let mut record_ = record(
            node,
            "send",
            decision.decision,
            decision
                .reasons
                .iter()
                .map(|reason| reason.code.clone())
                .collect(),
            reason.message.clone(),
            policy,
            now,
        );
        record_.run = correlation.clone();
        store.decide(record_);
        let code = if decision.decision == Decision::RequireApproval {
            "APPROVAL_REQUIRED"
        } else {
            reason.code.as_str()
        };
        return Err(Refusal::new(code, reason.message, decision.next));
    }
    let edge_id = decision.edge.clone().unwrap_or_default();
    let edge = topology
        .edges
        .iter()
        .find(|edge| edge.id == edge_id)
        .cloned();
    let task = body["task_id"]
        .as_str()
        .map(str::to_string)
        .or_else(|| run.as_ref().map(|run| run.task_id.clone()))
        .or_else(|| topology.task_id.clone());
    let Some(task) = task else {
        return refused(
            store,
            Refusal::new(
                "TASK_REQUIRED",
                "a run needs a task id",
                "send again with --task",
            ),
        );
    };
    if let Some(run) = &run {
        if run.task_id != task {
            return refused(
                store,
                Refusal::new(
                    "TASK_MISMATCH",
                    format!("run '{}' is for task {}, not {task}", run.id, run.task_id),
                    "send within the run's task",
                ),
            );
        }
        if run.hops_used >= topology.limits.max_hops {
            if let Some(run) = store.runs.get_mut(&run.id) {
                run.state = RunState::BudgetExhausted;
                run.reason = Some("HOP_BUDGET_EXHAUSTED".into());
            }
            return refused(
                store,
                Refusal::new(
                    "BUDGET_EXHAUSTED",
                    format!(
                        "run '{}' used all {} hops; retries never replenish them",
                        run.id, topology.limits.max_hops
                    ),
                    "an operator starts a new run",
                ),
            );
        }
    }
    let node_budget = topology
        .node(node)
        .map_or(0, |node| node.budgets.max_messages);
    let sent_by_node = store
        .messages
        .values()
        .filter(|stored| {
            stored.message.correlation_id == run_id
                && stored.message.from == node
                && !run_id.is_empty()
        })
        .count() as u32;
    if sent_by_node >= node_budget {
        return refused(
            store,
            Refusal::new(
                "NODE_BUDGET_EXHAUSTED",
                format!("'{node}' sent its {node_budget} messages for this run"),
                "an operator raises the budget in the topology",
            ),
        );
    }
    let spend = payload["spend_units"].as_u64().unwrap_or(0);
    if spend > 0 {
        let used = run.as_ref().map_or(0, |run| run.spend_used);
        if used + spend > topology.limits.max_spend_units {
            return refused(
                store,
                Refusal::new(
                    "SPEND_EXHAUSTED",
                    format!(
                        "the run may report {} spend units; this would make {}",
                        topology.limits.max_spend_units,
                        used + spend
                    ),
                    "stop the work; the budget is shared by every node of the run",
                ),
            );
        }
    }
    let thread = body["thread_id"].as_str().map(str::to_string);
    if let Some(thread) = &thread {
        let count = store
            .messages
            .values()
            .filter(|stored| &stored.message.thread_id == thread)
            .count() as u32;
        if count >= topology.limits.max_messages_per_thread {
            return refused(
                store,
                Refusal::new(
                    "THREAD_BUDGET_EXHAUSTED",
                    format!("thread '{thread}' reached {count} messages"),
                    "start a new thread",
                ),
            );
        }
    }
    let revision = subject_in["revision"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if kind.is_request() && revision.is_empty() {
        return refused(
            store,
            Refusal::new(
                "REVISION_REQUIRED",
                "a request names the exact revision or worktree digest it is about",
                "send again with --revision",
            ),
        );
    }
    // Review loop progress: after a change request, only a new patch may enter the loop again
    if kind == Kind::InspectionRequest {
        if let Some(run) = &run {
            let asked =
                run.evidence.iter().rev().find(|evidence| {
                    !evidence.superseded && evidence.kind == Kind::InspectionResult
                });
            if let Some(last) = asked.filter(|last| last.verdict == "changes_requested") {
                let same_revision = last.revision == revision;
                let claimed = subject_in["artifact_ref"]
                    .as_str()
                    .and_then(|reference| store.artifacts.get(reference))
                    .map(|artifact| artifact.digest.clone());
                let new_digest = attachment["content"]
                    .as_str()
                    .map(|content| digest("network/artifact/v1", &[content.as_bytes()]))
                    .or(claimed);
                if same_revision || new_digest.as_ref() == last.digest.as_ref() {
                    return refused(store, Refusal::new("LOOP_NO_PROGRESS", format!("the reviewer asked for changes to revision {}; resubmit a new revision with a new patch", last.revision), "commit the revision and send the new patch"));
                }
            }
        }
    }
    // Gates: work for a node held by a join waits until the join is satisfied for this revision
    if kind == Kind::WorkRequest {
        if let Some(run) = &run {
            for join in topology.joins.iter().filter(|join| join.node == to) {
                let status = gate(topology, run, join);
                if status["satisfied"] != json!(true) {
                    let missing = strings(&status["missing"]).join(", ");
                    return refused(
                        store,
                        Refusal::new(
                            "DEPENDENCY_NOT_READY",
                            format!(
                                "'{to}' waits for join '{}' ({} {} for {}); missing: {}",
                                join.id,
                                join.verdict,
                                serde_json::to_string(&join.mode)
                                    .unwrap_or_default()
                                    .trim_matches('"'),
                                run.revision
                                    .as_ref()
                                    .map_or("this run".to_string(), |revision| format!(
                                        "revision {revision}"
                                    )),
                                if missing.is_empty() {
                                    "an eligible result".into()
                                } else {
                                    missing
                                }
                            ),
                            "wait for the required results",
                        ),
                    );
                }
            }
        }
    }
    // A bounded edge that counts this message stops the run once its loop is used up
    if let (Some(edge), Some(run)) = (&edge, &run) {
        if let Some(bound) = &edge.bound {
            let used = run.loops.get(&edge.id).copied().unwrap_or(0);
            if bound.counts(payload["verdict"].as_str().unwrap_or_default())
                && used >= bound.max_iterations
            {
                let run_id = run.id.clone();
                let refusal = exhaust_loop(store, &run_id, &edge.id, bound, now);
                return refused(store, refusal);
            }
        }
    }
    // Everything is decided: create the run when this request starts one
    let run_id = if run_id.is_empty() {
        store.next_run += 1;
        let id = format!("run-{}", store.next_run);
        store.runs.insert(
            id.clone(),
            Run {
                id: id.clone(),
                task_id: task.clone(),
                policy_version: policy.into(),
                started_at: now,
                deadline_at: now + topology.limits.deadline_seconds * 1000,
                state: RunState::Running,
                reason: None,
                hops_used: 0,
                spend_used: 0,
                loops: BTreeMap::new(),
                revision: None,
                digest: None,
                fleets: topology
                    .fleets
                    .iter()
                    .map(|fleet| (fleet.id.clone(), fleet.members.clone()))
                    .collect(),
                left: Vec::new(),
                evidence: Vec::new(),
                started_by: node.into(),
            },
        );
        id
    } else {
        run_id
    };
    let mut subject = Subject {
        revision: revision.clone(),
        anchors: strings(&subject_in["anchors"]),
        zones: strings(&subject_in["zones"]),
        flows: strings(&subject_in["flows"]),
        ..Subject::default()
    };
    let readers = recipients(topology, store.runs.get(&run_id), &to);
    if attachment.is_object() {
        match attach(store, dir, attachment, node, &run_id, now) {
            Ok(artifact) => {
                subject.artifact_ref = Some(artifact.reference.clone());
                subject.digest = Some(artifact.digest.clone());
            }
            Err(refusal) => return refused(store, refusal),
        }
    } else if let Some(reference) = subject_in["artifact_ref"].as_str() {
        let Some(artifact) = store.artifacts.get(reference).cloned() else {
            return refused(
                store,
                Refusal::new(
                    "ARTIFACT_NOT_READABLE",
                    format!("artifact '{reference}' does not exist here"),
                    "attach the patch",
                ),
            );
        };
        if !artifact.readers.iter().any(|reader| reader == node) {
            return refused(
                store,
                Refusal::new(
                    "ARTIFACT_NOT_READABLE",
                    format!("'{node}' may not read artifact '{reference}'"),
                    "attach a patch you own",
                ),
            );
        }
        if subject_in["digest"]
            .as_str()
            .is_some_and(|claimed| claimed != artifact.digest)
        {
            return refused(
                store,
                Refusal::new(
                    "DIGEST_MISMATCH",
                    format!("artifact '{reference}' has another digest than the message claims"),
                    "send the reference without a digest; the broker sets it",
                ),
            );
        }
        subject.artifact_ref = Some(reference.into());
        subject.digest = Some(artifact.digest);
    } else if kind == Kind::InspectionRequest {
        return refused(store, Refusal::new("ARTIFACT_REQUIRED", "an inspection request carries the exact patch (an attachment or an artifact reference)", "attach the patch"));
    }
    if let Some(reference) = &subject.artifact_ref {
        if let Some(artifact) = store.artifacts.get_mut(reference) {
            for reader in &readers {
                if !artifact.readers.contains(reader) {
                    artifact.readers.push(reader.clone());
                }
            }
        }
    }
    // Supersession: a new revision replaces open inspections of older ones
    let mut superseded = Vec::new();
    if kind == Kind::InspectionRequest {
        let run = store.runs.get_mut(&run_id).expect("run exists");
        run.revision = Some(revision.clone());
        run.digest = subject.digest.clone();
        for stored in store.messages.values_mut() {
            if stored.message.correlation_id == run_id
                && stored.message.kind == Kind::InspectionRequest
                && stored.message.subject.revision != revision
                && stored.delivery.state.is_open()
            {
                stored.delivery.set(
                    DeliveryState::Superseded,
                    &format!("SUPERSEDED_BY revision {revision}"),
                    now,
                );
                stored.delivery.work = Some(WorkState::Superseded);
                stored.delivery.lease = None;
                superseded.push(stored.message.message_id.clone());
            }
        }
    }
    let run = store.runs.get_mut(&run_id).expect("run exists");
    run.hops_used += 1;
    run.spend_used += spend;
    if let Some(edge) = &edge {
        if let Some(bound) = &edge.bound {
            if bound.counts(payload["verdict"].as_str().unwrap_or_default()) {
                *run.loops.entry(edge.id.clone()).or_default() += 1;
            }
        }
    }
    let remaining = topology.limits.max_hops.saturating_sub(run.hops_used);
    store.next_message += 1;
    let message_id = format!("m-{}", store.next_message);
    let thread_id = match thread {
        Some(thread) => thread,
        None => {
            store.next_thread += 1;
            format!("thread-{}", store.next_thread)
        }
    };
    let ttl = body["ttl_seconds"]
        .as_u64()
        .unwrap_or(900)
        .clamp(1, MAX_TTL_SECONDS);
    let message = Message {
        schema_version: MESSAGE_SCHEMA,
        message_id: message_id.clone(),
        sequence: store.next_message,
        thread_id,
        correlation_id: run_id.clone(),
        causation_id: body["causation_id"].as_str().map(str::to_string),
        tenant_id: topology.tenant_id.clone(),
        repository_id: topology.repository_id.clone(),
        task_id: task,
        from: node.into(),
        to: to.clone(),
        kind,
        subject,
        payload,
        policy_version: policy.into(),
        ttl_seconds: ttl,
        remaining_hops: remaining,
        idempotency_key: key,
        content_digest: content_digest.clone(),
        sent_at: now,
    };
    // Nobody to deliver to now: no recipient is connected, directly or through a wrapper (a
    // wrapper in wake mode counts as connected: it starts the agent when work is queued)
    let waiting = readers
        .iter()
        .all(|reader| matches!(presence(store, reader, now), "disconnected" | "unknown"));
    let mut delivery = Delivery {
        state: DeliveryState::Queued,
        attempts: 0,
        next_attempt_at: now,
        work: kind.is_request().then_some(WorkState::Queued),
        lease: None,
        effects: Vec::new(),
        fetched: Vec::new(),
        holder: None,
        reason: None,
        result: None,
        result_of: body["reply_to"].as_str().map(str::to_string),
        system: false,
        history: Vec::new(),
        edge: None,
        held: None,
    };
    delivery.edge = edge.as_ref().map(|edge| edge.id.clone());
    let paused_edge = edge.as_ref().and_then(|edge| {
        store
            .edges
            .get(&edge.id)
            .filter(|state| state.held)
            .map(|state| (edge.id.clone(), state.reason.clone().unwrap_or_default()))
    });
    if let Some((edge_id, why)) = paused_edge {
        delivery.held = Some("edge_paused".into());
        delivery.set(DeliveryState::Held, &format!("HELD_EDGE_PAUSED: an operator holds edge '{edge_id}' ({why}); 'crane network edge release {edge_id}' or 'crane message release ID' lets it go"), now);
    } else if let Some(edge) = edge
        .as_ref()
        .filter(|edge| edge.delivery == DeliveryMode::Hold)
    {
        delivery.held = Some("edge".into());
        delivery.set(DeliveryState::Held, &format!("HELD_BY_EDGE: edge '{}' holds every message for a person; 'crane message release ID' delivers it", edge.id), now);
    } else if waiting {
        delivery.set(DeliveryState::WaitingForAgent, "WAITING_FOR_AGENT: the recipient is not connected and no wrapper is waiting to wake it ('crane agent wrap NODE --wake -- PROGRAM'); it is delivered at its next authorized contact", now);
    } else {
        delivery.set(DeliveryState::Queued, "PERSISTED", now);
    }
    let mut decision_record = record(
        node,
        "send",
        Decision::Allow,
        decision
            .reasons
            .iter()
            .map(|reason| reason.code.clone())
            .collect(),
        decision
            .reasons
            .iter()
            .map(|reason| reason.message.clone())
            .collect::<Vec<_>>()
            .join("; "),
        policy,
        now,
    );
    decision_record.run = Some(run_id.clone());
    decision_record.message = Some(message_id.clone());
    decision_record.execution = Some("SUCCESS".into());
    let decision_id = store.decide(decision_record);
    store
        .idempotency
        .insert(idempotency, (message_id.clone(), content_digest));
    let state = delivery.state;
    store.messages.insert(
        message_id.clone(),
        Stored {
            message: message.clone(),
            delivery,
        },
    );
    Ok(json!({
        "duplicate": false, "message": message, "state": state, "decision_id": decision_id, "edge": edge_id,
        "reasons": decision.reasons.iter().map(|reason| reason.code.clone()).collect::<Vec<_>>(),
        "superseded": superseded, "notes": notes,
    }))
}

/** A loop bound is used up: the run stops, keeps its evidence, and cancels what is open
 * Input
    - store: &mut Store - store
    - run_id: &str - run
    - edge: &str - the bounded edge
    - bound: &LoopBound - its bound
    - now: u64 - Unix milliseconds
 * Output
    - Refusal LOOP_BUDGET_EXHAUSTED
*/
fn exhaust_loop(
    store: &mut Store,
    run_id: &str,
    edge: &str,
    bound: &LoopBound,
    now: u64,
) -> Refusal {
    if let Some(run) = store.runs.get_mut(run_id) {
        run.state = RunState::BudgetExhausted;
        run.reason = Some(format!(
            "LOOP_BUDGET_EXHAUSTED: edge {edge} reached {} iterations; exit action {}",
            bound.max_iterations, bound.exit
        ));
    }
    for stored in store
        .messages
        .values_mut()
        .filter(|stored| stored.message.correlation_id == run_id && stored.delivery.state.is_open())
    {
        stored
            .delivery
            .set(DeliveryState::Cancelled, "LOOP_BUDGET_EXHAUSTED", now);
        stored.delivery.lease = None;
        if stored.delivery.work.is_some() {
            stored.delivery.work = Some(WorkState::Cancelled);
        }
    }
    let what = if bound.counts_verdict == "*" {
        "message(s)".to_string()
    } else {
        format!("{} result(s)", bound.counts_verdict)
    };
    Refusal::new(
        "LOOP_BUDGET_EXHAUSTED",
        format!(
            "edge {edge} allows {} {what}; the run stopped (exit action {}) and kept its evidence",
            bound.max_iterations, bound.exit
        ),
        "a person decides how to continue",
    )
}

/** What a recipient sees of a message: no other node's private data, no artifact content (only the
 * restricted reference)
 * Input
    - stored: &Stored - message
 * Output
    - Value
*/
fn view(stored: &Stored) -> Value {
    let message = &stored.message;
    json!({
        "message_id": message.message_id, "sequence": message.sequence, "thread_id": message.thread_id,
        "run": message.correlation_id, "causation_id": message.causation_id, "task_id": message.task_id,
        "from": message.from, "to": message.to, "kind": message.kind, "subject": message.subject,
        "payload": message.payload, "policy_version": message.policy_version, "sent_at": message.sent_at,
        "expires_at": message.sent_at + message.ttl_seconds * 1000, "remaining_hops": message.remaining_hops,
        "state": stored.delivery.state, "work": stored.delivery.work, "attempts": stored.delivery.attempts,
        "redelivery": stored.delivery.attempts > 1, "lease": stored.delivery.lease, "reason": stored.delivery.reason,
        "result": stored.delivery.result, "result_of": stored.delivery.result_of, "system": stored.delivery.system,
    })
}

/** Deliver a node's actionable messages: persisted ones it has not received, and unacknowledged ones
 * whose backoff passed (at-least-once); each is re-checked against the current topology
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - recipient
    - body: &Value - {all: bool} to list every open message too
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {node, delivered: [...], open: [...], backpressure, cursor}
*/
fn inbox(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let operator = store
        .nodes
        .get(node)
        .map(|state| state.operator)
        .unwrap_or_default();
    let in_flight = store
        .messages
        .values()
        .filter(|stored| {
            stored.delivery.state == DeliveryState::Accepted
                && stored
                    .delivery
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.holder == node)
        })
        .count();
    let backpressure = in_flight >= MAX_IN_FLIGHT;
    let runs = store.runs.clone();
    let mut delivered = Vec::new();
    let mut decisions = Vec::new();
    let ids = store
        .ordered()
        .iter()
        .map(|stored| stored.message.message_id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        if delivered.len() >= MAX_BATCH {
            break;
        }
        let stored = store.messages.get_mut(&id).expect("listed");
        let run = runs.get(&stored.message.correlation_id);
        if !addressed_to(stored, run, node) {
            continue;
        }
        let due = match stored.delivery.state {
            DeliveryState::Queued | DeliveryState::WaitingForAgent => true,
            DeliveryState::Delivered => now >= stored.delivery.next_attempt_at,
            _ => false,
        };
        if !due || run.is_some_and(|run| run.state == RunState::Paused) {
            continue;
        }
        if operator == Operator::Paused
            || (operator == Operator::Draining && stored.message.kind.is_request())
        {
            continue;
        }
        if backpressure && stored.message.kind.is_request() {
            continue;
        }
        // Re-evaluated at delivery: the topology may have changed since the message was sent
        if !stored.delivery.system {
            let check = decide_send(
                topology,
                run,
                &stored.message.from,
                &stored.message.to,
                stored.message.kind,
                &stored.message.payload,
                now,
            );
            if check.decision != Decision::Allow {
                let code = check
                    .reasons
                    .last()
                    .map(|reason| reason.code.clone())
                    .unwrap_or_default();
                stored.delivery.set(
                    DeliveryState::DeadLettered,
                    &format!("POLICY_CHANGED: {code}"),
                    now,
                );
                let mut record_ = record(
                    node,
                    "deliver",
                    Decision::Deny,
                    vec!["POLICY_CHANGED".into(), code],
                    format!("message {id} is no longer permitted by the active topology"),
                    policy,
                    now,
                );
                record_.message = Some(id.clone());
                record_.run = Some(stored.message.correlation_id.clone());
                decisions.push(record_);
                continue;
            }
        }
        stored.delivery.attempts += 1;
        let backoff = (1000u64 << stored.delivery.attempts.min(6)).min(60_000);
        stored.delivery.next_attempt_at = now + backoff;
        let reason = if stored.delivery.attempts > 1 {
            "REDELIVERED: no receipt yet"
        } else {
            "DELIVERED"
        };
        stored.delivery.set(DeliveryState::Delivered, reason, now);
        delivered.push(view(stored));
    }
    for record_ in decisions {
        store.decide(record_);
    }
    // A held message waits for a person: its recipient learns only that one waits, not what it says
    let held = store
        .messages
        .values()
        .filter(|stored| {
            stored.delivery.state == DeliveryState::Held
                && addressed_to(stored, runs.get(&stored.message.correlation_id), node)
        })
        .count();
    let open = store
        .ordered()
        .into_iter()
        .filter(|stored| {
            addressed_to(stored, runs.get(&stored.message.correlation_id), node)
                && stored.delivery.state != DeliveryState::Held
                && (stored.delivery.state.is_open() || body["all"] == json!(true))
        })
        .map(view)
        .collect::<Vec<_>>();
    Ok(json!({
        "node": node, "operator": operator, "delivered": delivered, "open": open, "held": held,
        "backpressure": backpressure, "in_flight": in_flight, "cursor": store.next_message,
    }))
}

/** Acknowledge receipt of a delivered message (idempotent)
 * Input
    - store: &mut Store - store
    - node: &str - recipient
    - body: &Value - {message_id}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {message_id, state, already}
*/
fn ack(store: &mut Store, node: &str, body: &Value, now: u64) -> Outcome {
    let id = body["message_id"].as_str().unwrap_or_default();
    let runs = store.runs.clone();
    let Some(stored) = store.messages.get_mut(id) else {
        return Err(Refusal::new(
            "UNKNOWN_MESSAGE",
            format!("there is no message '{id}' for you"),
            "list your inbox",
        ));
    };
    if !addressed_to(stored, runs.get(&stored.message.correlation_id), node) {
        return Err(Refusal::new(
            "UNKNOWN_MESSAGE",
            format!("there is no message '{id}' for you"),
            "list your inbox",
        ));
    }
    match stored.delivery.state {
        DeliveryState::Delivered => {
            let terminal = !stored.message.kind.is_request();
            stored.delivery.set(
                if terminal {
                    DeliveryState::Completed
                } else {
                    DeliveryState::Received
                },
                "RECEIPT_ACKNOWLEDGED",
                now,
            );
            Ok(json!({"message_id": id, "state": stored.delivery.state, "already": false}))
        }
        DeliveryState::Queued | DeliveryState::WaitingForAgent => Err(Refusal::new(
            "NOT_DELIVERED",
            format!("message '{id}' has not been delivered yet"),
            "read your inbox first",
        )),
        state => Ok(
            json!({"message_id": id, "state": state, "already": true, "reasons": ["ALREADY_ACKNOWLEDGED"]}),
        ),
    }
}

/** Accept (lease) a request: exclusive across fleet members, fenced by a generation, re-checked
 * against the operator state, the topology, and the gates
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - recipient
    - body: &Value - {message_id}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {message_id, lease, reconcile}
*/
fn accept(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let id = body["message_id"].as_str().unwrap_or_default().to_string();
    let runs = store.runs.clone();
    let operator = store
        .nodes
        .get(node)
        .map(|state| (state.operator, state.epoch))
        .unwrap_or_default();
    let Some(stored) = store.messages.get(&id).cloned() else {
        return refuse(
            store,
            node,
            "accept",
            Refusal::new(
                "UNKNOWN_MESSAGE",
                format!("there is no message '{id}' for you"),
                "list your inbox",
            ),
            policy,
            None,
            now,
        );
    };
    let run_id = stored.message.correlation_id.clone();
    let deny = |store: &mut Store, refusal: Refusal| {
        refuse(
            store,
            node,
            "accept",
            refusal,
            policy,
            Some(run_id.clone()),
            now,
        )
    };
    let run = runs.get(&run_id);
    if !stored.message.kind.is_request() {
        return deny(
            store,
            Refusal::new(
                "NOT_A_REQUEST",
                format!(
                    "{} needs no acceptance; acknowledge it",
                    stored.message.kind.name()
                ),
                "ack the message",
            ),
        );
    }
    if stored.message.to.starts_with("fleet:") {
        if let Some(holder) = stored
            .delivery
            .holder
            .as_ref()
            .filter(|holder| *holder != node)
        {
            return deny(
                store,
                Refusal::new(
                    "LEASE_HELD",
                    format!("'{holder}' already accepted this request"),
                    "take another request",
                ),
            );
        }
    }
    if !addressed_to(&stored, run, node) {
        return deny(
            store,
            Refusal::new(
                "UNKNOWN_MESSAGE",
                format!("there is no message '{id}' for you"),
                "list your inbox",
            ),
        );
    }
    match operator.0 {
        Operator::Enabled => {}
        Operator::Draining => {
            return deny(
                store,
                Refusal::new(
                    "NODE_DRAINING",
                    "a draining node takes no new work",
                    "finish accepted work",
                ),
            )
        }
        _ => {
            return deny(
                store,
                Refusal::new(
                    "NODE_PAUSED",
                    "a paused node takes no work",
                    "wait for an operator to resume it",
                ),
            )
        }
    }
    if run.is_some_and(|run| run.state != RunState::Running) {
        return deny(
            store,
            Refusal::new(
                "RUN_NOT_RUNNING",
                format!("run {run_id} is {:?}", run.map(|run| run.state)),
                "wait for the run to resume",
            ),
        );
    }
    match stored.delivery.state {
        DeliveryState::Delivered | DeliveryState::Received => {}
        DeliveryState::Accepted
            if stored
                .delivery
                .lease
                .as_ref()
                .is_some_and(|lease| lease.holder == node) =>
        {
            return Ok(
                json!({"message_id": id, "lease": stored.delivery.lease, "already": true, "reasons": ["ALREADY_ACCEPTED"]}),
            );
        }
        DeliveryState::Accepted => {
            return deny(
                store,
                Refusal::new(
                    "LEASE_HELD",
                    "another worker holds this request",
                    "take another request",
                ),
            )
        }
        DeliveryState::Superseded => {
            return deny(
                store,
                Refusal::new(
                    "SUPERSEDED",
                    format!("{id} asks about an obsolete revision; a newer one replaced it"),
                    "inspect the newest request",
                ),
            )
        }
        DeliveryState::Queued | DeliveryState::WaitingForAgent => {
            return deny(
                store,
                Refusal::new("NOT_DELIVERED", "read your inbox first", "read your inbox"),
            )
        }
        other => {
            return deny(
                store,
                Refusal::new("CLOSED", format!("{id} is {other:?}"), "list your inbox"),
            )
        }
    }
    let check = decide_send(
        topology,
        run,
        &stored.message.from,
        &stored.message.to,
        stored.message.kind,
        &stored.message.payload,
        now,
    );
    if check.decision != Decision::Allow {
        let code = check
            .reasons
            .last()
            .map(|reason| reason.code.clone())
            .unwrap_or_default();
        return deny(
            store,
            Refusal::new(
                "POLICY_CHANGED",
                format!("the active topology no longer permits this request ({code})"),
                "ask the sender to resend under the current policy",
            ),
        );
    }
    if stored.message.kind == Kind::WorkRequest {
        if let Some(run) = run {
            for join in topology.joins.iter().filter(|join| join.node == node) {
                if gate(topology, run, join)["satisfied"] != json!(true) {
                    return deny(
                        store,
                        Refusal::new(
                            "DEPENDENCY_NOT_READY",
                            format!(
                                "join '{}' is not satisfied for the current revision",
                                join.id
                            ),
                            "wait for the required results",
                        ),
                    );
                }
            }
        }
    }
    store.next_lease += 1;
    let generation = store.next_lease;
    let seconds = topology
        .node(node)
        .map_or(900, |node| node.budgets.max_runtime_seconds);
    let lease = Lease {
        holder: node.into(),
        generation,
        epoch: operator.1,
        expires_at: now + seconds * 1000,
    };
    let stored = store.messages.get_mut(&id).expect("exists");
    stored.delivery.lease = Some(lease.clone());
    stored.delivery.holder = Some(node.into());
    let reconcile = stored
        .delivery
        .effects
        .iter()
        .filter(|effect| effect.state == EffectState::Unknown)
        .map(|effect| effect.key.clone())
        .collect::<Vec<_>>();
    if reconcile.is_empty() {
        stored.delivery.work = Some(WorkState::Accepted);
    }
    stored.delivery.set(
        DeliveryState::Accepted,
        &format!("LEASED generation {generation}"),
        now,
    );
    let mut record_ = record(
        node,
        "accept",
        Decision::Allow,
        vec!["LEASE_GRANTED".into()],
        format!("'{node}' leased {id} (generation {generation})"),
        policy,
        now,
    );
    record_.run = Some(run_id);
    record_.message = Some(id.clone());
    store.decide(record_);
    Ok(json!({"message_id": id, "lease": lease, "reconcile": reconcile, "already": false}))
}

/** Check a lease presented by a worker: current generation, same epoch, not expired
 * Input
    - stored: &Stored - request
    - node: &str - worker
    - generation: u64 - presented generation
    - epoch: u64 - the worker's current epoch
    - now: u64 - Unix milliseconds
 * Output
    - Result<(), Refusal>
*/
fn fenced(
    stored: &Stored,
    node: &str,
    generation: u64,
    epoch: u64,
    now: u64,
) -> Result<(), Refusal> {
    match &stored.delivery.lease {
        Some(lease)
            if lease.holder == node
                && lease.generation == generation
                && lease.epoch == epoch
                && lease.expires_at > now =>
        {
            Ok(())
        }
        Some(lease) if lease.holder == node && lease.generation == generation => Err(Refusal::new(
            "STALE_LEASE",
            "your lease expired or was revoked",
            "accept the request again",
        )),
        Some(lease) => Err(Refusal::new(
            "STALE_LEASE",
            format!(
                "the request is leased under generation {} now; you presented {generation}",
                lease.generation
            ),
            "accept the request again",
        )),
        None => Err(Refusal::new(
            "STALE_LEASE",
            "the request is not leased; your lease was lost",
            "accept the request again",
        )),
    }
}

/** Return the result of an accepted request: fenced by the lease, verified against the assignment
 * (reviewed digest, required evidence actually fetched), linked to its input revision, and routed
 * back along a permitted edge
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - worker
    - body: &Value - {message_id, kind, payload, lease, idempotency_key}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
fn reply(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let id = body["message_id"].as_str().unwrap_or_default().to_string();
    let Some(request) = store.messages.get(&id).cloned() else {
        return refuse(
            store,
            node,
            "reply",
            Refusal::new(
                "UNKNOWN_MESSAGE",
                format!("there is no request '{id}' for you"),
                "list your inbox",
            ),
            policy,
            None,
            now,
        );
    };
    let run_id = request.message.correlation_id.clone();
    let deny = |store: &mut Store, refusal: Refusal| {
        refuse(
            store,
            node,
            "reply",
            refusal,
            policy,
            Some(run_id.clone()),
            now,
        )
    };
    let kind = match Kind::parse(body["kind"].as_str().unwrap_or_default()) {
        Ok(kind) => kind,
        Err(error) => {
            return deny(
                store,
                Refusal::new("UNKNOWN_KIND", error, "use a result kind"),
            )
        }
    };
    let expected = match request.message.kind {
        Kind::InspectionRequest => vec![Kind::InspectionResult, Kind::Failure],
        Kind::WorkRequest => vec![Kind::Completion, Kind::Failure],
        _ => Vec::new(),
    };
    if !expected.contains(&kind) {
        return deny(
            store,
            Refusal::new(
                "WRONG_RESULT_KIND",
                format!(
                    "{} answers {}; a {} cannot",
                    expected
                        .iter()
                        .map(|kind| kind.name())
                        .collect::<Vec<_>>()
                        .join(" or "),
                    request.message.kind.name(),
                    kind.name()
                ),
                "reply with the kind the request expects",
            ),
        );
    }
    let epoch = store.nodes.get(node).map_or(0, |state| state.epoch);
    let generation = body["lease"].as_u64().unwrap_or(0);
    let superseded = request.delivery.state == DeliveryState::Superseded;
    if !superseded {
        if let Err(refusal) = fenced(&request, node, generation, epoch, now) {
            return deny(store, refusal);
        }
    } else if request.delivery.holder.as_deref() != Some(node) && request.message.to != node {
        return deny(
            store,
            Refusal::new(
                "UNKNOWN_MESSAGE",
                format!("there is no request '{id}' for you"),
                "list your inbox",
            ),
        );
    }
    if request
        .delivery
        .effects
        .iter()
        .any(|effect| effect.state == EffectState::Unknown)
    {
        return deny(
            store,
            Refusal::new(
                "RECONCILE_REQUIRED",
                "an effect of this work has an unknown outcome",
                "reconcile it with 'crane message effect ID reconcile KEY --happened yes|no'",
            ),
        );
    }
    let payload = if body["payload"].is_null() {
        json!({})
    } else {
        body["payload"].clone()
    };
    if let Err(refusal) = check_payload(kind, &payload) {
        return deny(store, refusal);
    }
    let worker = topology.node(node).cloned();
    let verdict = payload["verdict"]
        .as_str()
        .unwrap_or(if kind == Kind::Completion {
            "pass"
        } else {
            "fail"
        })
        .to_string();
    // Verifier checks: a result names what it reviewed and cites the evidence the assignment needs
    let mut assessment = "COMPLIANT";
    let correction = |message: String| {
        Refusal::new(
            "RESULT_REJECTED",
            message,
            "correct the result and reply again under the same lease",
        )
    };
    if kind == Kind::InspectionResult {
        if !["pass", "changes_requested", "fail"].contains(&verdict.as_str()) {
            return deny(
                store,
                correction("the verdict must be pass, changes_requested, or fail".into()),
            );
        }
        let reviewed = payload["reviewed_digest"].as_str();
        let wanted = request.message.subject.digest.clone().unwrap_or_default();
        match reviewed {
            None => return deny(store, Refusal { code: "RESULT_DIGEST_MISSING".into(), ..correction(format!("the result must name the digest it reviewed (reviewed_digest); the patch you were asked to inspect has digest {wanted}")) }),
            Some(value) if value != wanted && !wanted.starts_with(value) || value.len() < 12 => return deny(store, Refusal { code: "RESULT_DIGEST_MISMATCH".into(), ..correction(format!("reviewed_digest does not match the patch you were asked to inspect ({})", &wanted[..wanted.len().min(16)])) }),
            _ => {}
        }
        if let Some(reference) = &request.message.subject.artifact_ref {
            if !request
                .delivery
                .fetched
                .contains(&format!("artifact:{reference}"))
            {
                return deny(store, Refusal { code: "ARTIFACT_NOT_READ".into(), ..correction(format!("read the patch first ('crane message artifact {reference}'); a finding must come from the patch itself")) });
            }
        }
        let findings = payload["findings"].as_array().cloned().unwrap_or_default();
        if findings.len() > 20
            || findings.iter().any(|finding| {
                finding["summary"]
                    .as_str()
                    .is_none_or(|summary| summary.is_empty() || summary.chars().count() > 500)
            })
        {
            return deny(store, correction("findings must be at most 20 items, each with a summary of at most 500 characters".into()));
        }
        if verdict == "changes_requested" && findings.is_empty() {
            return deny(
                store,
                correction("a change request lists at least one finding".into()),
            );
        }
    }
    if verdict == "pass" {
        let mut needed = worker
            .as_ref()
            .map(|worker| worker.result_evidence.clone())
            .unwrap_or_default();
        needed.extend(strings(&request.message.payload["requires_evidence"]));
        needed.sort();
        needed.dedup();
        let cited = payload["evidence"].as_array().cloned().unwrap_or_default();
        for need in &needed {
            let cites = cited
                .iter()
                .any(|item| item["kind"].as_str() == Some(need.as_str()));
            let fetched = match need.as_str() {
                "flow_context" => request
                    .delivery
                    .fetched
                    .iter()
                    .any(|item| item.starts_with("flow_context")),
                "suite" => cited.iter().any(|item| {
                    item["kind"] == json!("suite")
                        && item["exit_code"] == json!(0)
                        && item["command"].as_str().is_some_and(|command| {
                            worker.as_ref().is_some_and(|worker| {
                                worker.commands.iter().any(|allowed| allowed == command)
                            })
                        })
                }),
                _ => true,
            };
            let empty = need == "flow_context"
                && fetched
                && request
                    .delivery
                    .fetched
                    .iter()
                    .filter(|item| item.starts_with("flow_context"))
                    .all(|item| item == "flow_context:none");
            if cites && empty {
                let mut record_ = record(
                    node,
                    "reply",
                    Decision::Deny,
                    vec!["FLOW_CONTEXT_EMPTY".into()],
                    "a pass cited Flow context, but no Flow covers the patch's files".into(),
                    policy,
                    now,
                );
                record_.assessment = Some("UNRESOLVED".into());
                record_.run = Some(run_id.clone());
                record_.message = Some(id.clone());
                store.decide(record_);
                return Err(Refusal::new("FLOW_CONTEXT_EMPTY", "no Flow covers the files of this patch, so the Flow context you fetched is empty and cannot support a pass", "request changes or fail it, or ask the owner to cover the files with a Flow (or drop flow_context from this node's result_evidence in a signed change)"));
            }
            if !cites || !fetched {
                assessment = "UNRESOLVED";
                let mut record_ = record(
                    node,
                    "reply",
                    Decision::Deny,
                    vec!["RESULT_EVIDENCE_MISSING".into()],
                    format!("a passing result needs '{need}' evidence"),
                    policy,
                    now,
                );
                record_.assessment = Some(assessment.into());
                record_.run = Some(run_id.clone());
                record_.message = Some(id.clone());
                store.decide(record_);
                let how = match need.as_str() {
                    "flow_context" => "fetch the Flow context through the broker ('crane message context ID') and cite it as {\"kind\":\"flow_context\"}".to_string(),
                    "suite" => "run an approved command and cite {\"kind\":\"suite\",\"command\":\"...\",\"exit_code\":0,\"output_digest\":\"...\"}".to_string(),
                    other => format!("cite {{\"kind\":\"{other}\"}}"),
                };
                return Err(Refusal::new("RESULT_EVIDENCE_MISSING", format!("a passing result must cite '{need}' evidence that was actually obtained; {how}"), "correct the result and reply again under the same lease"));
            }
        }
    }
    // Route the result back along a permitted edge
    let to = request.message.from.clone();
    let check = decide_send(
        topology,
        store.runs.get(&run_id),
        node,
        &to,
        kind,
        &payload,
        now,
    );
    if check.decision != Decision::Allow {
        let reason = check
            .reasons
            .last()
            .cloned()
            .map(|reason| (reason.code, reason.message))
            .unwrap_or_default();
        return deny(store, Refusal::new(&reason.0, reason.1, check.next));
    }
    let edge = check
        .edge
        .as_ref()
        .and_then(|edge| topology.edges.iter().find(|item| &item.id == edge))
        .cloned();
    let Some(run) = store.runs.get(&run_id).cloned() else {
        return deny(
            store,
            Refusal::new("UNKNOWN_RUN", "the request's run is gone", "list runs"),
        );
    };
    if !superseded && run.state != RunState::Running {
        return deny(
            store,
            Refusal::new(
                "RUN_NOT_RUNNING",
                format!("run {run_id} is {:?}", run.state),
                "wait for the run to resume",
            ),
        );
    }
    if let Some(bound) = edge.as_ref().and_then(|edge| edge.bound.clone()) {
        let used = run
            .loops
            .get(edge.as_ref().map_or("", |edge| edge.id.as_str()))
            .copied()
            .unwrap_or(0);
        if bound.counts(&verdict) && used >= bound.max_iterations && !superseded {
            let refusal = exhaust_loop(
                store,
                &run_id,
                edge.as_ref().map_or("", |edge| edge.id.as_str()),
                &bound,
                now,
            );
            return deny(store, refusal);
        }
        if bound.counts(&verdict)
            && run.started_at + bound.deadline_seconds * 1000 < now
            && !superseded
        {
            return deny(
                store,
                Refusal::new(
                    "LOOP_DEADLINE_PASSED",
                    "the review loop's deadline passed",
                    "a person decides how to continue",
                ),
            );
        }
    }
    store.next_message += 1;
    let result_id = format!("m-{}", store.next_message);
    let mut decision_record = record(
        node,
        "reply",
        Decision::Allow,
        check
            .reasons
            .iter()
            .map(|reason| reason.code.clone())
            .collect(),
        format!("result of {id}: {verdict}"),
        policy,
        now,
    );
    decision_record.assessment = Some(assessment.into());
    decision_record.execution = Some(if kind == Kind::Failure {
        "FAILURE".into()
    } else {
        "SUCCESS".into()
    });
    decision_record.run = Some(run_id.clone());
    decision_record.message = Some(result_id.clone());
    if superseded {
        decision_record.reasons.push("RESULT_SUPERSEDED".into());
    }
    let decision_id = store.decide(decision_record);
    let message = Message {
        schema_version: MESSAGE_SCHEMA,
        message_id: result_id.clone(),
        sequence: store.next_message,
        thread_id: request.message.thread_id.clone(),
        correlation_id: run_id.clone(),
        causation_id: Some(id.clone()),
        tenant_id: topology.tenant_id.clone(),
        repository_id: topology.repository_id.clone(),
        task_id: request.message.task_id.clone(),
        from: node.into(),
        to: to.clone(),
        kind,
        subject: request.message.subject.clone(),
        payload: payload.clone(),
        policy_version: policy.into(),
        ttl_seconds: 3600,
        remaining_hops: topology.limits.max_hops.saturating_sub(run.hops_used + 1),
        idempotency_key: body["idempotency_key"]
            .as_str()
            .map_or_else(|| format!("reply:{id}:{generation}"), str::to_string),
        content_digest: digest_json("network/reply/v1", &payload),
        sent_at: now,
    };
    let mut delivery = Delivery {
        state: DeliveryState::Queued,
        attempts: 0,
        next_attempt_at: now,
        work: None,
        lease: None,
        effects: Vec::new(),
        fetched: Vec::new(),
        holder: None,
        reason: None,
        result: None,
        result_of: Some(id.clone()),
        system: false,
        history: Vec::new(),
        edge: None,
        held: None,
    };
    if superseded {
        delivery.set(DeliveryState::Superseded, "RESULT_SUPERSEDED: it answers an obsolete revision and cannot satisfy the current gate", now);
    } else {
        delivery.set(DeliveryState::Queued, "PERSISTED", now);
    }
    store
        .messages
        .insert(result_id.clone(), Stored { message, delivery });
    let run = store.runs.get_mut(&run_id).expect("exists");
    run.hops_used += 1;
    if let (Some(edge), false) = (&edge, superseded) {
        if edge
            .bound
            .as_ref()
            .is_some_and(|bound| bound.counts(&verdict))
        {
            *run.loops.entry(edge.id.clone()).or_default() += 1;
        }
    }
    run.evidence.push(Evidence {
        message_id: result_id.clone(),
        request_id: id.clone(),
        kind,
        from: node.into(),
        revision: request.message.subject.revision.clone(),
        digest: request.message.subject.digest.clone(),
        verdict: verdict.clone(),
        attempt: generation,
        decision_id: decision_id.clone(),
        superseded,
        at: now,
    });
    let finishes =
        topology.completes_on.is_empty() || topology.completes_on.iter().any(|id| id == node);
    if kind == Kind::Completion && verdict == "pass" && !superseded && finishes {
        run.state = RunState::Completed;
        run.reason = Some(format!("COMPLETED by {node} ({result_id})"));
    }
    let request_mut = store.messages.get_mut(&id).expect("exists");
    if !superseded {
        request_mut.delivery.result = Some(result_id.clone());
        request_mut.delivery.lease = None;
        request_mut.delivery.work = Some(match (kind, verdict.as_str()) {
            (Kind::Failure, _) | (_, "fail") => WorkState::Failed,
            (_, "changes_requested") => WorkState::ChangesRequested,
            _ => WorkState::Succeeded,
        });
        let state = if kind == Kind::Failure {
            DeliveryState::Failed
        } else {
            DeliveryState::Completed
        };
        request_mut
            .delivery
            .set(state, &format!("ANSWERED by {result_id}"), now);
    }
    // Gates now satisfied are announced to the waiting node (when it subscribes)
    let mut announced = Vec::new();
    if !superseded {
        let run = store.runs.get(&run_id).cloned().expect("exists");
        for join in &topology.joins {
            let status = gate(topology, &run, join);
            let waiting = topology
                .node(&join.node)
                .is_some_and(|node| node.subscribes.contains(&Kind::DependencyReady));
            let already = store.messages.values().any(|stored| {
                stored.delivery.system
                    && stored.message.correlation_id == run_id
                    && stored.message.to == join.node
                    && stored.message.subject.revision == run.revision.clone().unwrap_or_default()
                    && stored.message.payload["join"] == json!(join.id)
            });
            if status["satisfied"] == json!(true) && waiting && !already {
                store.next_message += 1;
                let notice_id = format!("m-{}", store.next_message);
                let mut delivery = Delivery {
                    state: DeliveryState::Queued,
                    attempts: 0,
                    next_attempt_at: now,
                    work: None,
                    lease: None,
                    effects: Vec::new(),
                    fetched: Vec::new(),
                    holder: None,
                    reason: None,
                    result: None,
                    result_of: None,
                    system: true,
                    history: Vec::new(),
                    edge: None,
                    held: None,
                };
                delivery.set(DeliveryState::Queued, "GATE_SATISFIED", now);
                store.messages.insert(
                    notice_id.clone(),
                    Stored {
                        message: Message {
                            schema_version: MESSAGE_SCHEMA,
                            message_id: notice_id.clone(),
                            sequence: store.next_message,
                            thread_id: request.message.thread_id.clone(),
                            correlation_id: run_id.clone(),
                            causation_id: Some(result_id.clone()),
                            tenant_id: topology.tenant_id.clone(),
                            repository_id: topology.repository_id.clone(),
                            task_id: request.message.task_id.clone(),
                            from: "crane".into(),
                            to: join.node.clone(),
                            kind: Kind::DependencyReady,
                            subject: request.message.subject.clone(),
                            payload: json!({"join": join.id, "counted": status["counted"]}),
                            policy_version: policy.into(),
                            ttl_seconds: 3600,
                            remaining_hops: 0,
                            idempotency_key: format!(
                                "gate:{}:{}",
                                join.id,
                                run.revision.clone().unwrap_or_default()
                            ),
                            content_digest: String::new(),
                            sent_at: now,
                        },
                        delivery,
                    },
                );
                announced.push(notice_id);
            }
        }
    }
    Ok(json!({
        "message_id": result_id, "answers": id, "verdict": verdict, "superseded": superseded, "decision_id": decision_id,
        "assessment": assessment, "announced": announced,
        "reasons": if superseded { vec!["RESULT_SUPERSEDED"] } else { vec!["RESULT_ACCEPTED"] },
    }))
}

/** Read a restricted artifact: access is enforced on every dereference, and the read is recorded as
 * evidence on the request that referenced it
 * Input
    - broker: &Broker - broker
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - reader
    - body: &Value - {reference}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {reference, digest, media_type, content}
*/
fn artifact(
    broker: &Broker,
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let reference = body["reference"].as_str().unwrap_or_default().to_string();
    let allowed = topology
        .node(node)
        .is_some_and(|node| node.allows("artifact.read"));
    let Some(artifact) = store.artifacts.get(&reference).cloned() else {
        return refuse(
            store,
            node,
            "artifact.read",
            Refusal::new(
                "ARTIFACT_NOT_READABLE",
                format!("artifact '{reference}' does not exist"),
                "read an artifact addressed to you",
            ),
            policy,
            None,
            now,
        );
    };
    if !allowed || !artifact.readers.iter().any(|reader| reader == node) {
        return refuse(
            store,
            node,
            "artifact.read",
            Refusal::new(
                "ARTIFACT_NOT_READABLE",
                format!("'{node}' may not read artifact '{reference}'"),
                "read an artifact addressed to you",
            ),
            policy,
            Some(artifact.run.clone()),
            now,
        );
    }
    if matches!(
        store.nodes.get(node).map(|state| state.operator),
        Some(Operator::Paused)
    ) {
        return refuse(
            store,
            node,
            "artifact.read",
            Refusal::new(
                "NODE_PAUSED",
                "a paused node reads nothing",
                "wait for an operator",
            ),
            policy,
            Some(artifact.run.clone()),
            now,
        );
    }
    let content = std::fs::read_to_string(
        broker
            .dir
            .join("artifacts")
            .join(format!("{reference}.txt")),
    )
    .map_err(|error| {
        Refusal::new(
            "STORE_ERROR",
            format!("artifact '{reference}' cannot be read: {error}"),
            "retry",
        )
    })?;
    if digest("network/artifact/v1", &[content.as_bytes()]) != artifact.digest {
        return refuse(
            store,
            node,
            "artifact.read",
            Refusal::new(
                "ARTIFACT_TAMPERED",
                format!("artifact '{reference}' no longer matches its digest"),
                "ask the sender to attach it again",
            ),
            policy,
            Some(artifact.run.clone()),
            now,
        );
    }
    let receipt = format!("artifact:{reference}");
    let runs = store.runs.clone();
    for stored in store.messages.values_mut() {
        if stored.message.subject.artifact_ref.as_deref() == Some(reference.as_str())
            && addressed_to(stored, runs.get(&stored.message.correlation_id), node)
            && !stored.delivery.fetched.contains(&receipt)
        {
            stored.delivery.fetched.push(receipt.clone());
        }
    }
    let mut record_ = record(
        node,
        "artifact.read",
        Decision::Allow,
        vec!["READ_SCOPE_PERMITS".into()],
        format!(
            "'{node}' read {reference}: it is a reader of the artifact and holds artifact.read"
        ),
        policy,
        now,
    );
    record_.run = Some(artifact.run.clone());
    record_.execution = Some("SUCCESS".into());
    store.decide(record_);
    let (content, redacted) = crate::telemetry::redact::redact(&content);
    Ok(
        json!({"reference": reference, "digest": artifact.digest, "media_type": artifact.media_type, "bytes": artifact.bytes, "content": content, "redacted": redacted}),
    )
}

/** Fetch the Flow context matching a request's subject, recorded as evidence on that request
 * Input
    - broker: &Broker - broker
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - node: &str - reader
    - body: &Value - {message_id}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {message_id, flows, text}
*/
fn flow_context(
    broker: &Broker,
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    node: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let id = body["message_id"].as_str().unwrap_or_default().to_string();
    if !topology
        .node(node)
        .is_some_and(|node| node.allows("flow.context.read"))
    {
        return refuse(
            store,
            node,
            "flow.context.read",
            Refusal::new(
                "OPERATION_NOT_ALLOWED",
                format!("'{node}' may not read Flow context"),
                "ask the owner for flow.context.read",
            ),
            policy,
            None,
            now,
        );
    }
    let runs = store.runs.clone();
    let Some(stored) = store
        .messages
        .get(&id)
        .filter(|stored| addressed_to(stored, runs.get(&stored.message.correlation_id), node))
        .cloned()
    else {
        return Err(Refusal::new(
            "UNKNOWN_MESSAGE",
            format!("there is no message '{id}' for you"),
            "list your inbox",
        ));
    };
    let governance = crate::governance::zones::load(&broker.workspace).unwrap_or_default();
    let book = crate::flow::model::FlowBook::of(&broker.state).unwrap_or_default();
    let runtime = broker
        .workspace
        .trust()
        .map(|trust| trust.runtime())
        .unwrap_or_default();
    let mut flows = stored.message.subject.flows.clone();
    let mut uncovered = Vec::new();
    if flows.is_empty() {
        // The flows covering the files the patch touches: the same per-file resolution the hooks
        // use (entry points, stages, includes), plus each flow's include globs
        let patch = stored
            .message
            .subject
            .artifact_ref
            .as_ref()
            .and_then(|reference| {
                std::fs::read_to_string(
                    broker
                        .dir
                        .join("artifacts")
                        .join(format!("{reference}.txt")),
                )
                .ok()
            })
            .unwrap_or_default();
        let touched = patch
            .lines()
            .filter_map(|line| line.strip_prefix("+++ b/"))
            .map(str::to_string)
            .collect::<Vec<_>>();
        let limits =
            crate::governance::zones::cached_limits(&broker.workspace, &broker.state, &runtime)
                .unwrap_or_default();
        for path in &touched {
            let mut covered = false;
            if let Some(limit) = limits.get(path) {
                for entity in &limit.entities {
                    if let Some(flow) = entity.strip_prefix("flow:") {
                        covered = true;
                        if !flows.iter().any(|known| known == flow) {
                            flows.push(flow.to_string());
                        }
                    }
                }
            }
            for flow in &governance.flows {
                if flow
                    .include
                    .iter()
                    .any(|pattern| crate::platform::glob::matches(pattern, path))
                {
                    covered = true;
                    if !flows.iter().any(|known| known == &flow.id) {
                        flows.push(flow.id.clone());
                    }
                }
            }
            if !covered {
                uncovered.push(path.clone());
            }
        }
    }
    let texts = flows
        .iter()
        .map(|flow| {
            // The Flow's knowledge, then the signed context packs its owner attached
            let mut text = crate::flow::context::text(&runtime, &book, &governance, flow, None);
            let packs = governance
                .flows
                .iter()
                .find(|item| &item.id == flow)
                .map(|item| item.context_packs.clone())
                .unwrap_or_default();
            for pack in governance
                .context_packs
                .iter()
                .filter(|pack| packs.contains(&pack.id))
            {
                text.push_str(&format!("\nContext pack {} v{}:", pack.id, pack.version));
                for line in &pack.content {
                    text.push_str(&format!("\n- {line}"));
                }
            }
            text
        })
        .collect::<Vec<_>>();
    let receipt = if flows.is_empty() {
        "flow_context:none".to_string()
    } else {
        format!("flow_context:{}", flows.join(","))
    };
    if let Some(stored) = store.messages.get_mut(&id) {
        if !stored.delivery.fetched.contains(&receipt) {
            stored.delivery.fetched.push(receipt.clone());
        }
    }
    let mut record_ = record(
        node,
        "flow.context.read",
        Decision::Allow,
        vec!["OPERATION_PERMITS".into()],
        format!("'{node}' fetched Flow context for {id} ({receipt})"),
        policy,
        now,
    );
    record_.run = Some(stored.message.correlation_id.clone());
    record_.execution = Some("SUCCESS".into());
    store.decide(record_);
    let text = if texts.is_empty() {
        format!("No Flow covers the files of this patch ({}), so there is no Flow context to apply. A pass cannot cite empty Flow context: request changes, fail it, or ask the owner to cover these files with a Flow.", uncovered.join(", "))
    } else {
        texts.join("\n\n")
    };
    Ok(
        json!({"message_id": id, "flows": flows, "uncovered": uncovered, "receipt": receipt, "text": text}),
    )
}

/** The effect ledger of accepted work: record an effect's intent before performing it, confirm it
 * after, and reconcile an unknown outcome before any retry
 * Input
    - store: &mut Store - store
    - policy: &str - policy version
    - node: &str - worker
    - body: &Value - {message_id, action: begin|done|reconcile, key, lease, happened, evidence}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {message_id, key, state}
*/
fn effect(store: &mut Store, policy: &str, node: &str, body: &Value, now: u64) -> Outcome {
    let id = body["message_id"].as_str().unwrap_or_default().to_string();
    let key = body["key"].as_str().unwrap_or_default().to_string();
    let action = body["action"].as_str().unwrap_or_default().to_string();
    let epoch = store.nodes.get(node).map_or(0, |state| state.epoch);
    let Some(stored) = store.messages.get(&id).cloned() else {
        return Err(Refusal::new(
            "UNKNOWN_MESSAGE",
            format!("there is no request '{id}' for you"),
            "list your inbox",
        ));
    };
    let run_id = stored.message.correlation_id.clone();
    if key.is_empty() || key.len() > 120 {
        return Err(Refusal::new(
            "EFFECT_KEY_REQUIRED",
            "name the effect with a stable key",
            "give KEY",
        ));
    }
    let generation = body["lease"].as_u64().unwrap_or(0);
    if let Err(refusal) = fenced(&stored, node, generation, epoch, now) {
        return refuse(store, node, "effect", refusal, policy, Some(run_id), now);
    }
    let existing = stored
        .delivery
        .effects
        .iter()
        .find(|effect| effect.key == key)
        .cloned();
    let (state, execution, code) =
        match (
            action.as_str(),
            existing.as_ref().map(|effect| effect.state),
        ) {
            ("begin", Some(EffectState::Done)) => {
                return Err(Refusal::new(
                    "ALREADY_DONE",
                    format!("effect '{key}' already happened; it is not repeated"),
                    "continue with the result",
                ))
            }
            ("begin", Some(EffectState::Unknown)) => {
                return Err(Refusal::new(
                    "RECONCILE_REQUIRED",
                    format!("effect '{key}' has an unknown outcome"),
                    "reconcile it first",
                ))
            }
            ("begin", _) => (EffectState::Intended, None, "EFFECT_INTENDED"),
            ("done", Some(EffectState::Intended)) => {
                (EffectState::Done, Some("SUCCESS"), "EFFECT_DONE")
            }
            ("done", _) => {
                return Err(Refusal::new(
                    "EFFECT_NOT_BEGUN",
                    format!("effect '{key}' was not begun under this lease"),
                    "begin it first",
                ))
            }
            ("reconcile", Some(EffectState::Unknown)) => match body["happened"].as_str() {
                Some("yes") => (EffectState::Done, Some("SUCCESS"), "RECONCILED_DONE"),
                Some("no") => (EffectState::NotDone, None, "RECONCILED_NOT_DONE"),
                _ => return Err(Refusal::new(
                    "HAPPENED_REQUIRED",
                    "say whether the effect happened (--happened yes|no) after checking its target",
                    "check the target and answer",
                )),
            },
            ("reconcile", _) => {
                return Err(Refusal::new(
                    "NOTHING_TO_RECONCILE",
                    format!("effect '{key}' has no unknown outcome"),
                    "continue",
                ))
            }
            _ => {
                return Err(Refusal::new(
                    "EFFECT_ACTION",
                    "the action is begin, done, or reconcile",
                    "fix the action",
                ))
            }
        };
    let stored = store.messages.get_mut(&id).expect("exists");
    stored.delivery.effects.retain(|effect| effect.key != key);
    stored.delivery.effects.push(Effect {
        key: key.clone(),
        state,
        generation,
        evidence: body["evidence"].as_str().map(str::to_string),
        at: now,
    });
    if stored
        .delivery
        .effects
        .iter()
        .all(|effect| effect.state != EffectState::Unknown)
        && stored.delivery.work == Some(WorkState::Reconcile)
    {
        stored.delivery.work = Some(WorkState::Accepted);
    }
    if state == EffectState::Intended {
        stored.delivery.work = Some(WorkState::Running);
    }
    let mut record_ = record(
        node,
        &format!("effect.{action}"),
        Decision::Allow,
        vec![code.into()],
        format!("effect '{key}' of {id}: {state:?}"),
        policy,
        now,
    );
    record_.execution = execution.map(str::to_string);
    record_.run = Some(run_id);
    record_.message = Some(id.clone());
    store.decide(record_);
    Ok(json!({"message_id": id, "key": key, "state": state, "reasons": [code]}))
}

/** A wrapper's heartbeat: presence only; it never changes the operator state
 * Input
    - store: &mut Store - store
    - node: &str - node
    - body: &Value - {instance, provider_session, connected}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {node, operator, presence}
*/
fn heartbeat(store: &mut Store, node: &str, body: &Value, now: u64) -> Outcome {
    let state = store.nodes.entry(node.to_string()).or_default();
    state.wrapper = Some(Wrapper {
        instance: body["instance"]
            .as_str()
            .unwrap_or("cli")
            .chars()
            .take(64)
            .collect(),
        provider_session: body["provider_session"]
            .as_str()
            .map(|text| text.chars().take(128).collect()),
        connected: body["connected"].as_bool().unwrap_or(true),
        at: now,
        wake: body["wake"].as_bool().unwrap_or(false),
        running: body["running"].as_str().map(|text| {
            crate::telemetry::redact::redact(text)
                .0
                .chars()
                .take(160)
                .collect()
        }),
        running_since: body["running_since"].as_u64(),
    });
    let operator = state.operator;
    Ok(json!({"node": node, "operator": operator, "presence": presence(store, node, now)}))
}

/** Each node's outcomes in the runs it took part in, for model recommendations
 * Input
    - store: &Store - store
    - topology: &Topology - topology
 * Output
    - Value {nodes: {ID: {runs, finished, completed, failed, denials, lease_lost, failures, revisions}}}
*/
pub(crate) fn quality(store: &Store, topology: &Topology) -> Value {
    let mut nodes = serde_json::Map::new();
    for node in &topology.nodes {
        let id = node.id.as_str();
        let mut runs = store
            .messages
            .values()
            .filter(|stored| {
                stored.message.from == id
                    || addressed_to(stored, store.runs.get(&stored.message.correlation_id), id)
            })
            .map(|stored| stored.message.correlation_id.clone())
            .collect::<Vec<_>>();
        runs.sort();
        runs.dedup();
        let state = |run: &String| store.runs.get(run).map(|run| run.state);
        let finished = runs
            .iter()
            .filter(|run| {
                !matches!(
                    state(run),
                    Some(RunState::Running | RunState::Paused) | None
                )
            })
            .count();
        let completed = runs
            .iter()
            .filter(|run| state(run) == Some(RunState::Completed))
            .count();
        let failed = runs
            .iter()
            .filter(|run| {
                matches!(
                    state(run),
                    Some(RunState::Failed | RunState::BudgetExhausted)
                )
            })
            .count();
        let denials = store
            .decisions
            .iter()
            .filter(|decision| {
                decision.node == id
                    && decision.decision == Decision::Deny
                    && decision.operation != "deliver"
            })
            .count();
        let lease_lost = store
            .messages
            .values()
            .filter(|stored| {
                stored.message.to == id
                    && stored
                        .delivery
                        .history
                        .iter()
                        .any(|step| step.reason.starts_with("LEASE_EXPIRED"))
            })
            .count();
        let failures = store
            .messages
            .values()
            .filter(|stored| {
                stored.message.from == id
                    && (stored.message.kind == Kind::Failure
                        || stored.message.payload["verdict"] == "fail")
            })
            .count();
        let revisions = store
            .messages
            .values()
            .filter(|stored| {
                stored.message.to == id && stored.message.payload["verdict"] == "changes_requested"
            })
            .count();
        nodes.insert(
            id.to_string(),
            json!({"runs": runs.len(), "finished": finished, "completed": completed, "failed": failed, "denials": denials,
                "lease_lost": lease_lost, "failures": failures, "revisions": revisions}),
        );
    }
    json!({"nodes": nodes})
}

/** Runs that finished this recently still show in the live view (milliseconds) */
const LIVE_RECENT_MS: u64 = 10 * 60 * 1000;

/** The live state of the network: where each run is now (the nodes holding its work, what they
 * process, and since when), what waits on which node, what each wrapper is running, edge traffic,
 * and the latest events. Without detail it carries structure only (no payload text), as uploads do
 * Input
    - store: &Store - store
    - topology: &Topology - topology
    - detail: bool - include the summary or question of each message (local views only)
    - now: u64 - Unix milliseconds
 * Output
    - Value {at, runs, nodes, edges, held}
*/
pub(crate) fn live(store: &Store, topology: &Topology, detail: bool, now: u64) -> Value {
    let since = |stored: &Stored, state: DeliveryState| {
        let name = format!("{state:?}");
        stored
            .delivery
            .history
            .iter()
            .rev()
            .find(|step| step.state == name)
            .map(|step| step.at)
    };
    let text = |stored: &Stored| -> Value {
        if !detail {
            return Value::Null;
        }
        let payload = &stored.message.payload;
        ["summary", "question", "verdict"]
            .iter()
            .find_map(|key| payload[*key].as_str())
            .map_or(Value::Null, |value| {
                json!(value.chars().take(160).collect::<String>())
            })
    };
    let mut runs = store
        .runs
        .values()
        .filter(|run| matches!(run.state, RunState::Running | RunState::Paused) || store.messages.values().any(|stored| stored.message.correlation_id == run.id && stored.delivery.history.last().is_some_and(|step| now.saturating_sub(step.at) <= LIVE_RECENT_MS)))
        .map(|run| {
            let messages = store.ordered().into_iter().filter(|stored| stored.message.correlation_id == run.id).collect::<Vec<_>>();
            let active = messages
                .iter()
                .filter(|stored| stored.delivery.state == DeliveryState::Accepted)
                .map(|stored| json!({
                    "node": stored.delivery.lease.as_ref().map(|lease| lease.holder.clone()), "message_id": stored.message.message_id,
                    "kind": stored.message.kind, "from": stored.message.from, "revision": stored.message.subject.revision,
                    "artifact": stored.message.subject.artifact_ref, "since": since(stored, DeliveryState::Accepted),
                    "lease_expires_at": stored.delivery.lease.as_ref().map(|lease| lease.expires_at), "work": stored.delivery.work, "text": text(stored),
                }))
                .collect::<Vec<_>>();
            let waiting = messages
                .iter()
                .filter(|stored| stored.delivery.state.is_open() && stored.delivery.state != DeliveryState::Accepted)
                .map(|stored| json!({
                    "to": stored.message.to, "message_id": stored.message.message_id, "kind": stored.message.kind, "from": stored.message.from,
                    "state": stored.delivery.state, "edge": stored.delivery.edge, "since": stored.delivery.history.last().map(|step| step.at), "text": text(stored),
                }))
                .collect::<Vec<_>>();
            let mut at = active.iter().filter_map(|item| item["node"].as_str().map(String::from)).collect::<Vec<_>>();
            if at.is_empty() {
                at = waiting.iter().filter_map(|item| item["to"].as_str().map(String::from)).collect();
            }
            at.sort();
            at.dedup();
            let mut events = messages
                .iter()
                .flat_map(|stored| stored.delivery.history.iter().map(move |step| json!({
                    "at": step.at, "message_id": stored.message.message_id, "kind": stored.message.kind,
                    "from": stored.message.from, "to": stored.message.to, "state": step.state,
                    "reason": step.reason.split(':').next().unwrap_or_default(),
                })))
                .collect::<Vec<_>>();
            events.sort_by_key(|event| std::cmp::Reverse(event["at"].as_u64().unwrap_or(0)));
            events.truncate(12);
            json!({
                "id": run.id, "task_id": run.task_id, "state": run.state, "reason": run.reason, "revision": run.revision,
                "started_at": run.started_at, "elapsed_ms": now.saturating_sub(run.started_at), "deadline_at": run.deadline_at,
                "hops_used": run.hops_used, "max_hops": topology.limits.max_hops, "loops": run.loops,
                "at": at, "active": active, "waiting": waiting, "events": events,
            })
        })
        .collect::<Vec<_>>();
    runs.sort_by_key(|run| std::cmp::Reverse(run["started_at"].as_u64().unwrap_or(0)));
    let nodes = topology
        .nodes
        .iter()
        .map(|node| {
            let state = store.nodes.get(&node.id).cloned().unwrap_or_default();
            let open_to = |filter: &dyn Fn(DeliveryState) -> bool| store.messages.values().filter(|stored| addressed_to(stored, store.runs.get(&stored.message.correlation_id), &node.id) && filter(stored.delivery.state)).count();
            let working = store.messages.values().filter(|stored| stored.delivery.lease.as_ref().is_some_and(|lease| lease.holder == node.id)).count();
            let wrapper = state.wrapper.clone();
            json!({
                "id": node.id, "role": node.role, "provider": node.provider, "presence": presence(store, &node.id, now), "operator": state.operator,
                "working": working, "queued": open_to(&|state| matches!(state, DeliveryState::Queued | DeliveryState::WaitingForAgent | DeliveryState::Delivered | DeliveryState::Received)),
                "held": open_to(&|state| state == DeliveryState::Held),
                "running": wrapper.as_ref().and_then(|wrapper| wrapper.running.clone()), "running_since": wrapper.as_ref().and_then(|wrapper| wrapper.running_since),
                "wakeable": wrapper.as_ref().is_some_and(|wrapper| wrapper.wake && wrapper.connected && now.saturating_sub(wrapper.at) <= PRESENCE_WINDOW_MS),
                "last_contact": state.last_contact,
            })
        })
        .collect::<Vec<_>>();
    let edges = topology
        .edges
        .iter()
        .map(|edge| json!({
            "id": edge.id, "from": edge.from, "to": edge.to, "delivery": edge.delivery,
            "held": store.edges.get(&edge.id).is_some_and(|state| state.held),
            "in_flight": store.messages.values().filter(|stored| stored.delivery.edge.as_deref() == Some(edge.id.as_str()) && stored.delivery.state.is_open()).count(),
        }))
        .collect::<Vec<_>>();
    let held = store
        .messages
        .values()
        .filter(|stored| stored.delivery.state == DeliveryState::Held)
        .count();
    json!({"at": now, "runs": runs, "nodes": nodes, "edges": edges, "held": held})
}

/** Most sessions kept in the store */
const MAX_SESSIONS: usize = 500;

/** Record what one agent session of a node used, as its provider's CLI reported it; the runs it
 * worked on are the runs the node acted in during the session
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - node: &str - authenticated node
    - body: &Value - {provider, model, started_at, ended_at, exit_code, input_tokens, output_tokens,
      cost_usd, source}
    - now: u64 - Unix milliseconds
 * Output
    - Value {session}
*/
fn record_usage(
    store: &mut Store,
    topology: &Topology,
    node: &str,
    body: &Value,
    now: u64,
) -> Value {
    let started_at = body["started_at"].as_u64().unwrap_or(now).min(now);
    let ended_at = body["ended_at"]
        .as_u64()
        .unwrap_or(now)
        .clamp(started_at, now);
    let mut runs = store
        .decisions
        .iter()
        .filter(|decision| {
            decision.node == node && decision.at >= started_at && decision.at <= ended_at
        })
        .filter_map(|decision| decision.run.clone())
        .collect::<Vec<_>>();
    runs.sort();
    runs.dedup();
    let provider = topology
        .node(node)
        .map(|node| node.provider.clone())
        .unwrap_or_default();
    let session = Session {
        id: format!(
            "s-{}",
            store
                .sessions
                .last()
                .and_then(|last| last.id.trim_start_matches("s-").parse::<u64>().ok())
                .unwrap_or(0)
                + 1
        ),
        node: node.into(),
        provider,
        model: body["model"]
            .as_str()
            .map(|text| text.chars().take(120).collect()),
        started_at,
        ended_at,
        exit_code: body["exit_code"].as_i64().map(|code| code as i32),
        input_tokens: body["input_tokens"].as_u64(),
        output_tokens: body["output_tokens"].as_u64(),
        cost_usd: body["cost_usd"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0),
        source: body["source"]
            .as_str()
            .unwrap_or("reported")
            .chars()
            .take(40)
            .collect(),
        runs,
    };
    store.sessions.push(session.clone());
    if store.sessions.len() > MAX_SESSIONS {
        let extra = store.sessions.len() - MAX_SESSIONS;
        store.sessions.drain(..extra);
    }
    json!({"session": session})
}

/** One node's own status
 * Input
    - store: &Store - store
    - topology: &Topology - topology
    - node: &str - node
    - now: u64 - Unix milliseconds
 * Output
    - Value
*/
fn node_status(store: &Store, topology: &Topology, node: &str, now: u64) -> Value {
    let rows = agents(store, topology, now);
    rows["agents"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == json!(node)).cloned())
        .unwrap_or(Value::Null)
}

/** Issue (or reinstate) a node's credential; the old one stops working at once
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - body: &Value - {node, reinstate}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome {node, token, epoch}
*/
fn issue_credential(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let node = body["node"].as_str().unwrap_or_default().to_string();
    if topology.node(&node).is_none() {
        return Err(Refusal::new(
            "UNKNOWN_NODE",
            format!("'{node}' is not a node of the active topology"),
            "approve a topology with the node first",
        ));
    }
    let state = store.nodes.entry(node.clone()).or_default();
    if state.operator == Operator::Revoked && body["reinstate"] != json!(true) {
        return Err(Refusal::new("REVOKED_FINAL", format!("'{node}' is revoked; a heartbeat or a new credential never reactivates it by itself"), "reinstate it explicitly with --reinstate"));
    }
    if state.operator == Operator::Expired {
        return Err(Refusal::new(
            "NODE_EXPIRED",
            format!("'{node}' has expired"),
            "renew it in the topology",
        ));
    }
    let secret = random_bytes(32).map_err(|error| Refusal::new("STORE_ERROR", error, "retry"))?;
    let token = format!("cnt.{node}.{}", hex(&secret));
    state.credential = Some(credential_digest(&token));
    state.epoch += 1;
    state.operator = Operator::Enabled;
    state.reason = Some("CREDENTIAL_ISSUED".into());
    state.changed_at = now;
    let epoch = state.epoch;
    // A new credential replaces the old one: leases granted under the old epoch are fenced off
    for stored in store.messages.values_mut() {
        if stored
            .delivery
            .lease
            .as_ref()
            .is_some_and(|lease| lease.holder == node && lease.epoch != epoch)
        {
            lose_lease(&mut stored.delivery, "CREDENTIAL_REPLACED", now);
        }
    }
    store.decide(record(
        &node,
        "credential",
        Decision::Allow,
        vec!["CREDENTIAL_ISSUED".into()],
        format!("an admin issued a credential for '{node}' (epoch {epoch})"),
        policy,
        now,
    ));
    Ok(json!({"node": node, "token": token, "epoch": epoch}))
}

/** The nodes that depend on a node through delegation (children, grandchildren, ...)
 * Input
    - topology: &Topology - topology
    - node: &str - node
 * Output
    - Vec<String> in breadth-first order
*/
fn dependents(topology: &Topology, node: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut frontier = vec![node.to_string()];
    while let Some(current) = frontier.pop() {
        for child in topology
            .nodes
            .iter()
            .filter(|child| child.parent.as_deref() == Some(current.as_str()))
        {
            if !found.contains(&child.id) && child.id != node {
                found.push(child.id.clone());
                frontier.push(child.id.clone());
            }
        }
    }
    found
}

/** An operator control of one node: pause, resume, drain, revoke (with a dry run that shows its
 * scope), or reroute its queued requests
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - body: &Value - {action, node, reason, to, dry_run}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
fn control(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let action = body["action"].as_str().unwrap_or_default().to_string();
    let node = body["node"].as_str().unwrap_or_default().to_string();
    let reason = body["reason"].as_str().unwrap_or_default().to_string();
    if topology.node(&node).is_none() {
        return Err(Refusal::new(
            "UNKNOWN_NODE",
            format!("'{node}' is not a node"),
            "name a node from 'crane agent list'",
        ));
    }
    if reason.trim().is_empty() {
        return Err(Refusal::new(
            "REASON_REQUIRED",
            "every control needs a reason",
            "give --reason TEXT",
        ));
    }
    let current = store
        .nodes
        .get(&node)
        .map(|state| state.operator)
        .unwrap_or_default();
    let set = |store: &mut Store, node: &str, operator: Operator, code: &str| {
        let state = store.nodes.entry(node.to_string()).or_default();
        state.operator = operator;
        state.reason = Some(format!("{code}: {reason}"));
        state.changed_at = now;
    };
    let result = match action.as_str() {
        "pause" | "resume" | "drain" => {
            let (target, code) = match action.as_str() {
                "pause" => (Operator::Paused, "PAUSED"),
                "drain" => (Operator::Draining, "DRAINING"),
                _ => (Operator::Enabled, "RESUMED"),
            };
            match current {
                Operator::Revoked => {
                    return Err(Refusal::new(
                        "REVOKED_FINAL",
                        format!("'{node}' is revoked"),
                        "reinstate it with a new credential",
                    ))
                }
                Operator::Expired => {
                    return Err(Refusal::new(
                        "NODE_EXPIRED",
                        format!("'{node}' has expired"),
                        "renew it in the topology",
                    ))
                }
                _ => {}
            }
            set(store, &node, target, code);
            json!({"node": node, "operator": target, "previous": current})
        }
        "revoke" => {
            let mut scope = vec![node.clone()];
            scope.extend(dependents(topology, &node));
            let queued = store
                .messages
                .values()
                .filter(|stored| {
                    scope.contains(&stored.message.to) && stored.delivery.state.is_open()
                })
                .count();
            let delegated = store
                .messages
                .values()
                .filter(|stored| {
                    scope.contains(&stored.message.from)
                        && stored.message.kind.is_request()
                        && stored.delivery.state.is_open()
                })
                .count();
            let leases = store
                .messages
                .values()
                .filter(|stored| {
                    stored
                        .delivery
                        .lease
                        .as_ref()
                        .is_some_and(|lease| scope.contains(&lease.holder))
                })
                .count();
            let effects = store
                .messages
                .values()
                .filter(|stored| {
                    stored
                        .delivery
                        .lease
                        .as_ref()
                        .is_some_and(|lease| scope.contains(&lease.holder))
                })
                .flat_map(|stored| stored.delivery.effects.iter())
                .filter(|effect| effect.state == EffectState::Intended)
                .count();
            let summary = json!({"nodes": scope, "queued_to_them": queued, "requests_they_sent": delegated, "leases": leases, "effects_in_flight": effects});
            if body["dry_run"] == json!(true) {
                return Ok(json!({"dry_run": true, "scope": summary}));
            }
            for member in &scope {
                let code = if member == &node {
                    "REVOKED"
                } else {
                    "DEPENDENT_REVOKED"
                };
                set(store, member, Operator::Revoked, code);
                let state = store.nodes.entry(member.clone()).or_default();
                state.credential = None;
                state.epoch += 1;
            }
            let runs = store.runs.clone();
            for stored in store.messages.values_mut() {
                let holder = stored
                    .delivery
                    .lease
                    .as_ref()
                    .map(|lease| lease.holder.clone());
                if holder.as_ref().is_some_and(|holder| scope.contains(holder)) {
                    lose_lease(&mut stored.delivery, "LEASE_REVOKED", now);
                }
                if !stored.delivery.state.is_open() {
                    continue;
                }
                if scope.contains(&stored.message.from) && stored.message.kind.is_request() {
                    stored.delivery.set(
                        DeliveryState::Cancelled,
                        &format!("PARENT_REVOKED: '{}' was revoked", stored.message.from),
                        now,
                    );
                    if stored.delivery.work.is_some()
                        && stored.delivery.work != Some(WorkState::Reconcile)
                    {
                        stored.delivery.work = Some(WorkState::Cancelled);
                    }
                } else if scope.contains(&stored.message.to)
                    || (stored.message.to.starts_with("fleet:")
                        && recipients(
                            topology,
                            runs.get(&stored.message.correlation_id),
                            &stored.message.to,
                        )
                        .iter()
                        .all(|member| scope.contains(member)))
                {
                    stored.delivery.set(
                        DeliveryState::DeadLettered,
                        "NODE_REVOKED: reroute it to another node",
                        now,
                    );
                }
            }
            for run in store
                .runs
                .values_mut()
                .filter(|run| run.state == RunState::Running)
            {
                for member in &scope {
                    if run.fleets.values().any(|members| members.contains(member))
                        && !run.left.contains(member)
                    {
                        run.left.push(member.clone());
                    }
                }
            }
            json!({"revoked": scope, "scope": summary})
        }
        "reroute" => {
            let to = body["to"].as_str().unwrap_or_default().to_string();
            let runs = store.runs.clone();
            let mut moved = Vec::new();
            let mut skipped = Vec::new();
            for stored in store.messages.values_mut() {
                let movable = stored.message.to == node
                    && matches!(
                        stored.delivery.state,
                        DeliveryState::Queued
                            | DeliveryState::WaitingForAgent
                            | DeliveryState::Delivered
                            | DeliveryState::Received
                            | DeliveryState::DeadLettered
                    )
                    && stored.delivery.lease.is_none()
                    && !stored.delivery.system;
                if !movable {
                    continue;
                }
                let check = decide_send(
                    topology,
                    runs.get(&stored.message.correlation_id),
                    &stored.message.from,
                    &to,
                    stored.message.kind,
                    &stored.message.payload,
                    now,
                );
                if check.decision == Decision::Allow {
                    stored.message.to = to.clone();
                    stored.delivery.attempts = 0;
                    stored.delivery.set(
                        DeliveryState::Queued,
                        &format!("REROUTED from '{node}'"),
                        now,
                    );
                    moved.push(stored.message.message_id.clone());
                } else {
                    skipped.push(json!({"message_id": stored.message.message_id, "reason": check.reasons.last().map(|reason| reason.code.clone())}));
                }
            }
            json!({"from": node, "to": to, "moved": moved, "skipped": skipped})
        }
        other => {
            return Err(Refusal::new(
                "UNKNOWN_CONTROL",
                format!("'{other}' is not a control"),
                "use pause, resume, drain, revoke, or reroute",
            ))
        }
    };
    store.decide(record(
        &node,
        &format!("control.{action}"),
        Decision::Allow,
        vec![format!("CONTROL_{}", action.to_ascii_uppercase())],
        format!("an admin ran {action} on '{node}': {reason}"),
        policy,
        now,
    ));
    Ok(result)
}

/** Where a message goes once it is no longer held: queued when a recipient is connected, else
 * waiting for its next contact
 * Input
    - store: &Store - store
    - topology: &Topology - topology
    - id: &str - message id
    - now: u64 - Unix milliseconds
 * Output
    - DeliveryState
*/
fn unheld_state(store: &Store, topology: &Topology, id: &str, now: u64) -> DeliveryState {
    let Some(stored) = store.messages.get(id) else {
        return DeliveryState::Queued;
    };
    let readers = recipients(
        topology,
        store.runs.get(&stored.message.correlation_id),
        &stored.message.to,
    );
    if readers
        .iter()
        .all(|reader| matches!(presence(store, reader, now), "disconnected" | "unknown"))
    {
        DeliveryState::WaitingForAgent
    } else {
        DeliveryState::Queued
    }
}

/** A person's control of message delivery: hold, release, drop, retry, or redirect one message,
 * or hold and release an edge. Every action needs a reason and is recorded; a redirect must be a
 * send the signed topology permits from the original sender
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - policy: &str - policy version
    - body: &Value - {action, message | edge, reason, to}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
fn delivery_control(
    store: &mut Store,
    topology: &Topology,
    policy: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    let action = body["action"].as_str().unwrap_or_default().to_string();
    let reason = body["reason"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    if reason.is_empty() {
        return Err(Refusal::new(
            "REASON_REQUIRED",
            "every delivery control needs a reason",
            "give --reason TEXT",
        ));
    }
    let decide = |store: &mut Store, target: &str, run: Option<String>, message: Option<String>| {
        let mut entry = record(
            "operator",
            &format!("delivery.{action}"),
            Decision::Allow,
            vec![format!("DELIVERY_{}", action.to_ascii_uppercase())],
            format!("an admin ran {action} on {target}: {reason}"),
            policy,
            now,
        );
        entry.run = run;
        entry.message = message;
        store.decide(entry)
    };
    if action == "edge_hold" || action == "edge_release" {
        let edge = body["edge"].as_str().unwrap_or_default().to_string();
        if !topology.edges.iter().any(|item| item.id == edge) {
            return Err(Refusal::new(
                "UNKNOWN_EDGE",
                format!("'{edge}' is not an edge of the signed topology"),
                "name an edge from 'crane network edges'",
            ));
        }
        let hold = action == "edge_hold";
        let state = store.edges.entry(edge.clone()).or_default();
        state.held = hold;
        state.reason = Some(reason.clone());
        state.changed_at = now;
        let mut released = Vec::new();
        if !hold {
            let ids = store
                .messages
                .values()
                .filter(|stored| {
                    stored.delivery.state == DeliveryState::Held
                        && stored.delivery.held.as_deref() == Some("edge_paused")
                        && stored.delivery.edge.as_deref() == Some(edge.as_str())
                })
                .map(|stored| stored.message.message_id.clone())
                .collect::<Vec<_>>();
            for id in ids {
                let next = unheld_state(store, topology, &id, now);
                let stored = store.messages.get_mut(&id).expect("listed");
                stored.delivery.held = None;
                stored
                    .delivery
                    .set(next, &format!("RELEASED: edge '{edge}' was released"), now);
                released.push(id);
            }
        }
        let decision = decide(store, &format!("edge '{edge}'"), None, None);
        return Ok(
            json!({"edge": edge, "held": hold, "released": released, "decision_id": decision}),
        );
    }
    let id = body["message"].as_str().unwrap_or_default().to_string();
    let Some(stored) = store.messages.get(&id).cloned() else {
        return Err(Refusal::new(
            "UNKNOWN_MESSAGE",
            format!("there is no message '{id}'"),
            "list messages with 'crane message held' or 'crane inbox NODE'",
        ));
    };
    let state = stored.delivery.state;
    let run = Some(stored.message.correlation_id.clone());
    let not_now = |what: &str| {
        Err(Refusal::new(
            "DELIVERY_STATE",
            format!(
                "{id} is {} and cannot be {what}",
                serde_json::to_string(&state)
                    .unwrap_or_default()
                    .trim_matches('"')
            ),
            "see 'crane message explain ID' for what can be done",
        ))
    };
    let result = match action.as_str() {
        "hold" => {
            if !matches!(
                state,
                DeliveryState::Queued | DeliveryState::WaitingForAgent | DeliveryState::Delivered
            ) {
                return not_now("held (only messages not yet received are)");
            }
            let entry = store.messages.get_mut(&id).expect("exists");
            entry.delivery.held = Some("operator".into());
            entry.delivery.set(
                DeliveryState::Held,
                &format!("HELD_BY_OPERATOR: {reason}"),
                now,
            );
            json!({"message_id": id, "state": DeliveryState::Held})
        }
        "release" => {
            if state != DeliveryState::Held {
                return not_now("released (it is not held)");
            }
            let next = unheld_state(store, topology, &id, now);
            let entry = store.messages.get_mut(&id).expect("exists");
            entry.delivery.held = None;
            entry
                .delivery
                .set(next, &format!("RELEASED: {reason}"), now);
            json!({"message_id": id, "state": next})
        }
        "drop" => {
            if !state.is_open() || state == DeliveryState::Accepted {
                return not_now("dropped (accepted work is stopped by cancelling its run)");
            }
            let entry = store.messages.get_mut(&id).expect("exists");
            entry.delivery.set(
                DeliveryState::Cancelled,
                &format!("DROPPED_BY_OPERATOR: {reason}"),
                now,
            );
            if entry.delivery.work.is_some() {
                entry.delivery.work = Some(WorkState::Cancelled);
            }
            json!({"message_id": id, "state": DeliveryState::Cancelled})
        }
        "retry" => {
            if state != DeliveryState::DeadLettered {
                return not_now("retried (only dead letters are)");
            }
            if now > stored.message.sent_at + stored.message.ttl_seconds * 1000 {
                return Err(Refusal::new(
                    "TTL_EXPIRED",
                    format!("{id} outlived its time to live"),
                    "the sender sends it again",
                ));
            }
            let check = decide_send(
                topology,
                store.runs.get(&stored.message.correlation_id),
                &stored.message.from,
                &stored.message.to,
                stored.message.kind,
                &stored.message.payload,
                now,
            );
            if check.decision != Decision::Allow {
                let code = check
                    .reasons
                    .last()
                    .map(|reason| reason.code.clone())
                    .unwrap_or_default();
                return Err(Refusal::new(
                    &code,
                    format!("the signed topology no longer permits {id}"),
                    "redirect it to a node that may take it",
                ));
            }
            let next = unheld_state(store, topology, &id, now);
            let entry = store.messages.get_mut(&id).expect("exists");
            entry.delivery.attempts = 0;
            entry.delivery.next_attempt_at = now;
            entry.delivery.set(next, &format!("RETRIED: {reason}"), now);
            json!({"message_id": id, "state": next})
        }
        "redirect" => {
            let to = body["to"].as_str().unwrap_or_default().to_string();
            if !matches!(
                state,
                DeliveryState::Queued
                    | DeliveryState::WaitingForAgent
                    | DeliveryState::Held
                    | DeliveryState::Delivered
                    | DeliveryState::DeadLettered
            ) || stored.delivery.lease.is_some()
                || stored.delivery.system
            {
                return not_now("redirected (only messages nobody accepted are)");
            }
            let check = decide_send(
                topology,
                store.runs.get(&stored.message.correlation_id),
                &stored.message.from,
                &to,
                stored.message.kind,
                &stored.message.payload,
                now,
            );
            if check.decision != Decision::Allow {
                let reason = check.reasons.last().cloned();
                return Err(Refusal::new(
                    "REDIRECT_NOT_PERMITTED",
                    format!(
                        "the signed topology does not let '{}' send {} to '{to}': {}",
                        stored.message.from,
                        stored.message.kind.name(),
                        reason.map(|reason| reason.message).unwrap_or_default()
                    ),
                    "redirect along an edge the sender has, or change the topology",
                ));
            }
            let readers = recipients(
                topology,
                store.runs.get(&stored.message.correlation_id),
                &to,
            );
            if let Some(reference) = &stored.message.subject.artifact_ref {
                if let Some(artifact) = store.artifacts.get_mut(reference) {
                    for reader in &readers {
                        if !artifact.readers.contains(reader) {
                            artifact.readers.push(reader.clone());
                        }
                    }
                }
            }
            let from_to = stored.message.to.clone();
            {
                let entry = store.messages.get_mut(&id).expect("exists");
                entry.message.to = to.clone();
                entry.delivery.attempts = 0;
                entry.delivery.held = None;
                entry.delivery.edge = check.edge.clone();
            }
            let next = unheld_state(store, topology, &id, now);
            let entry = store.messages.get_mut(&id).expect("exists");
            entry.delivery.set(
                next,
                &format!("REDIRECTED from '{from_to}' to '{to}': {reason}"),
                now,
            );
            json!({"message_id": id, "from": from_to, "to": to, "state": next})
        }
        other => {
            return Err(Refusal::new(
                "UNKNOWN_CONTROL",
                format!("'{other}' is not a delivery control"),
                "use hold, release, drop, retry, redirect, edge_hold, or edge_release",
            ))
        }
    };
    let decision = decide(store, &id, run, Some(id.clone()));
    let mut result = result;
    result["decision_id"] = json!(decision);
    Ok(result)
}

/** What can be done with a message in its current state, in plain words
 * Input
    - stored: &Stored - message
 * Output
    - Vec<String> commands a person may run
*/
fn next_actions(stored: &Stored) -> Vec<String> {
    let id = &stored.message.message_id;
    match stored.delivery.state {
        DeliveryState::Held => vec![
            format!("crane message release {id} --reason TEXT"),
            format!("crane message redirect {id} --to NODE --reason TEXT"),
            format!("crane message drop {id} --reason TEXT"),
        ],
        DeliveryState::Queued | DeliveryState::WaitingForAgent | DeliveryState::Delivered => vec![
            format!("crane message hold {id} --reason TEXT"),
            format!("crane message redirect {id} --to NODE --reason TEXT"),
            format!("crane message drop {id} --reason TEXT"),
        ],
        DeliveryState::Received => vec![format!("crane message drop {id} --reason TEXT")],
        DeliveryState::Accepted => vec![format!(
            "crane run cancel {} --reason TEXT",
            stored.message.correlation_id
        )],
        DeliveryState::DeadLettered => vec![
            format!("crane message retry {id} --reason TEXT"),
            format!("crane message redirect {id} --to NODE --reason TEXT"),
        ],
        _ => Vec::new(),
    }
}

/** An operator control of a run: pause or resume dispatch, or cancel it while keeping the evidence
 * of completed work
 * Input
    - store: &mut Store - store
    - policy: &str - policy version
    - body: &Value - {action, run, reason}
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
fn run_control(store: &mut Store, policy: &str, body: &Value, now: u64) -> Outcome {
    let action = body["action"].as_str().unwrap_or_default().to_string();
    let id = body["run"].as_str().unwrap_or_default().to_string();
    let reason = body["reason"].as_str().unwrap_or_default().to_string();
    if reason.trim().is_empty() {
        return Err(Refusal::new(
            "REASON_REQUIRED",
            "every control needs a reason",
            "give --reason TEXT",
        ));
    }
    let Some(run) = store.runs.get_mut(&id) else {
        return Err(Refusal::new(
            "UNKNOWN_RUN",
            format!("run '{id}' does not exist"),
            "list runs",
        ));
    };
    let previous = run.state;
    match (action.as_str(), previous) {
        ("pause", RunState::Running) => run.state = RunState::Paused,
        ("resume", RunState::Paused) => run.state = RunState::Running,
        ("cancel", RunState::Running | RunState::Paused) => run.state = RunState::Cancelled,
        (_, state) => {
            return Err(Refusal::new(
                "RUN_STATE",
                format!("run '{id}' is {state:?}; '{action}' does not apply"),
                "check the run's state",
            ))
        }
    }
    run.reason = Some(format!("{}: {reason}", action.to_ascii_uppercase()));
    let state = run.state;
    let mut cancelled = Vec::new();
    if state == RunState::Cancelled {
        for stored in store
            .messages
            .values_mut()
            .filter(|stored| stored.message.correlation_id == id)
        {
            if stored.delivery.lease.is_some() {
                lose_lease(&mut stored.delivery, "RUN_CANCELLED", now);
            }
            if stored.delivery.state.is_open() {
                stored.delivery.set(
                    DeliveryState::Cancelled,
                    &format!("RUN_CANCELLED: {reason}"),
                    now,
                );
                if stored.delivery.work.is_some()
                    && stored.delivery.work != Some(WorkState::Reconcile)
                {
                    stored.delivery.work = Some(WorkState::Cancelled);
                }
                cancelled.push(stored.message.message_id.clone());
            }
        }
    }
    let mut record_ = record(
        "operator",
        &format!("run.{action}"),
        Decision::Allow,
        vec![format!("RUN_{}", action.to_ascii_uppercase())],
        format!("an admin ran {action} on {id}: {reason}"),
        policy,
        now,
    );
    record_.run = Some(id.clone());
    store.decide(record_);
    let kept = store
        .runs
        .get(&id)
        .map(|run| run.evidence.len())
        .unwrap_or(0);
    Ok(
        json!({"run": id, "state": state, "previous": previous, "cancelled": cancelled, "evidence_kept": kept}),
    )
}

/** The agents view: one row per node with presence, operator state (a stale heartbeat is reported
 * apart from a deliberate pause), work, queue depth, and capabilities
 * Input
    - store: &Store - store
    - topology: &Topology - topology
    - now: u64 - Unix milliseconds
 * Output
    - Value {agents: [...]}
*/
pub(crate) fn agents(store: &Store, topology: &Topology, now: u64) -> Value {
    let rows = topology.nodes.iter().map(|node| {
        let state = store.nodes.get(&node.id).cloned().unwrap_or_default();
        let presence = presence(store, &node.id, now);
        let queue = store.messages.values().filter(|stored| addressed_to(stored, store.runs.get(&stored.message.correlation_id), &node.id) && matches!(stored.delivery.state, DeliveryState::Queued | DeliveryState::WaitingForAgent | DeliveryState::Delivered | DeliveryState::Received)).count();
        let waiting = store.messages.values().filter(|stored| addressed_to(stored, store.runs.get(&stored.message.correlation_id), &node.id) && stored.delivery.state == DeliveryState::WaitingForAgent).count();
        let pending = store.messages.values().filter(|stored| addressed_to(stored, store.runs.get(&stored.message.correlation_id), &node.id) && matches!(stored.delivery.state, DeliveryState::Queued | DeliveryState::WaitingForAgent)).count();
        let lease = store.ordered().into_iter().rev().find(|stored| stored.delivery.lease.as_ref().is_some_and(|lease| lease.holder == node.id));
        let current_task = lease.map(|stored| stored.message.task_id.clone()).or_else(|| {
            store.ordered().into_iter().rev().find(|stored| stored.message.from == node.id || stored.message.to == node.id).map(|stored| stored.message.task_id.clone())
        });
        let held = store.messages.values().filter(|stored| addressed_to(stored, store.runs.get(&stored.message.correlation_id), &node.id) && stored.delivery.state == DeliveryState::Held).count();
        let work = if lease.is_some() { "working" } else if waiting > 0 { "waiting_for_agent" } else if queue > 0 { "queued" } else { "idle" };
        let stale = presence == "disconnected" && state.operator == Operator::Enabled;
        json!({
            "id": node.id, "role": node.role, "provider": node.provider, "owner": node.owner, "agent": node.agent,
            "presence": presence, "operator": state.operator, "operator_reason": state.reason, "stale_heartbeat": stale,
            "work": work, "current_task": current_task, "queue_depth": queue, "pending": pending, "waiting_for_agent": waiting, "held": held,
            "last_contact": state.last_contact, "epoch": state.epoch, "credential": state.credential.is_some(),
            "wrapper": state.wrapper, "wakeable": state.wrapper.as_ref().is_some_and(|wrapper| wrapper.wake && wrapper.connected && now.saturating_sub(wrapper.at) <= PRESENCE_WINDOW_MS), "parent": node.parent, "capabilities": capabilities(&node.provider),
            "operations": node.operations, "read_scopes": node.read_scopes, "write_scopes": node.write_scopes,
            "commands": node.commands, "subscribes": node.subscribes, "delegation_ceiling": node.delegation_ceiling,
            "lease": lease.and_then(|stored| stored.delivery.lease.clone()), "working_revision": lease.map(|stored| stored.message.subject.revision.clone()),
        })
    }).collect::<Vec<_>>();
    json!({"agents": rows})
}

/** The full view of one run: state, budgets, loops, gates, the ordered handoff with decisions,
 * evidence linked to inputs, and dead letters
 * Input
    - store: &Store - store
    - topology: &Topology - topology
    - id: &str - run id
    - node: Option<&str> - limit decisions to one node
 * Output
    - Option<Value>
*/
pub(crate) fn run_view(
    store: &Store,
    topology: &Topology,
    id: &str,
    node: Option<&str>,
) -> Option<Value> {
    let run = store.runs.get(id)?;
    let handoff = store.ordered().into_iter().filter(|stored| stored.message.correlation_id == id).map(|stored| {
        json!({
            "message_id": stored.message.message_id, "sequence": stored.message.sequence, "thread_id": stored.message.thread_id,
            "from": stored.message.from, "to": stored.message.to, "kind": stored.message.kind,
            "revision": stored.message.subject.revision, "artifact_ref": stored.message.subject.artifact_ref, "digest": stored.message.subject.digest,
            "verdict": stored.message.payload["verdict"], "state": stored.delivery.state, "work": stored.delivery.work,
            "reason": stored.delivery.reason, "attempts": stored.delivery.attempts, "causation_id": stored.message.causation_id,
            "fetched": stored.delivery.fetched, "effects": stored.delivery.effects, "system": stored.delivery.system,
            "sent_at": stored.message.sent_at,
        })
    }).collect::<Vec<_>>();
    let decisions = store
        .decisions
        .iter()
        .filter(|decision| {
            decision.run.as_deref() == Some(id)
                || (decision.run.is_none() && node.is_some_and(|node| decision.node == node))
        })
        .filter(|decision| node.is_none_or(|node| decision.node == node))
        .cloned()
        .collect::<Vec<_>>();
    let gates = topology
        .joins
        .iter()
        .map(|join| gate(topology, run, join))
        .collect::<Vec<_>>();
    let loops = topology.edges.iter().filter_map(|edge| {
        let bound = edge.bound.as_ref()?;
        Some(json!({"edge": edge.id, "from": edge.from, "to": edge.to, "used": run.loops.get(&edge.id).copied().unwrap_or(0), "max": bound.max_iterations, "counts": bound.counts_verdict, "exit": bound.exit}))
    }).collect::<Vec<_>>();
    Some(json!({
        "run": run, "limits": topology.limits, "handoff": handoff, "gates": gates, "loops": loops,
        "decisions": decisions, "chain": store.verify_chain().map_or_else(|error| json!({"ok": false, "error": error}), |_| json!({"ok": true})),
    }))
}

/** Operator views (read-only): agents, inbox of a node, runs, one run, dead letters, decisions,
 * capabilities
 * Input
    - store: &mut Store - store
    - topology: &Topology - topology
    - op: &str - view
    - body: &Value - parameters
    - now: u64 - Unix milliseconds
 * Output
    - Outcome
*/
fn operator_view(
    store: &mut Store,
    topology: &Topology,
    op: &str,
    body: &Value,
    now: u64,
) -> Outcome {
    match op {
        "agents" => Ok(agents(store, topology, now)),
        "inbox_of" => {
            let node = body["node"].as_str().unwrap_or_default();
            if topology.node(node).is_none() {
                return Err(Refusal::new(
                    "UNKNOWN_NODE",
                    format!("'{node}' is not a node"),
                    "name a node",
                ));
            }
            let rows = store
                .ordered()
                .into_iter()
                .filter(|stored| {
                    addressed_to(stored, store.runs.get(&stored.message.correlation_id), node)
                        && (stored.delivery.state.is_open() || body["all"] == json!(true))
                })
                .map(view)
                .collect::<Vec<_>>();
            Ok(json!({"node": node, "open": rows}))
        }
        "runs" => {
            let rows = store.runs.values().map(|run| json!({
                "id": run.id, "task_id": run.task_id, "state": run.state, "reason": run.reason, "hops_used": run.hops_used,
                "max_hops": topology.limits.max_hops, "revision": run.revision, "loops": run.loops, "started_at": run.started_at,
                "messages": store.messages.values().filter(|stored| stored.message.correlation_id == run.id).count(),
                "open": store.messages.values().filter(|stored| stored.message.correlation_id == run.id && stored.delivery.state.is_open()).count(),
                "evidence": run.evidence.len(), "started_by": run.started_by,
            })).collect::<Vec<_>>();
            Ok(json!({"runs": rows}))
        }
        "run" => {
            let id = body["run"].as_str().unwrap_or_default();
            run_view(store, topology, id, body["node"].as_str()).ok_or_else(|| {
                Refusal::new(
                    "UNKNOWN_RUN",
                    format!("run '{id}' does not exist"),
                    "list runs",
                )
            })
        }
        "dead_letters" => {
            let rows = store
                .ordered()
                .into_iter()
                .filter(|stored| {
                    matches!(
                        stored.delivery.state,
                        DeliveryState::DeadLettered | DeliveryState::Expired
                    )
                })
                .map(view)
                .collect::<Vec<_>>();
            Ok(json!({"dead_letters": rows}))
        }
        "decisions" => {
            let rows = store
                .decisions
                .iter()
                .filter(|decision| {
                    body["node"]
                        .as_str()
                        .is_none_or(|node| decision.node == node)
                })
                .cloned()
                .collect::<Vec<_>>();
            Ok(json!({"decisions": rows, "chain": store.verify_chain().is_ok()}))
        }
        "capabilities" => Ok(json!({"providers": super::model::capability_matrix()})),
        "quality" => Ok(quality(store, topology)),
        "live" => {
            let mut snapshot = live(store, topology, body["detail"] == json!(true), now);
            if let Some(run) = body["run"].as_str().filter(|run| !run.is_empty()) {
                if !store.runs.contains_key(run) {
                    return Err(Refusal::new("RUN_NOT_FOUND", format!("no run {run}"), "crane run list"));
                }
                if let Some(runs) = snapshot["runs"].as_array_mut() {
                    runs.retain(|item| item["id"] == json!(run));
                }
            }
            Ok(snapshot)
        }
        "sessions" => {
            let node = body["node"].as_str();
            let rows = store
                .sessions
                .iter()
                .filter(|session| node.is_none_or(|node| session.node == node))
                .cloned()
                .collect::<Vec<_>>();
            Ok(json!({"sessions": rows}))
        }
        "held" => {
            let rows = store
                .ordered()
                .into_iter()
                .filter(|stored| stored.delivery.state == DeliveryState::Held)
                .map(|stored| {
                    let mut row = view(stored);
                    row["held"] = json!(stored.delivery.held);
                    row["edge"] = json!(stored.delivery.edge);
                    row["next"] = json!(next_actions(stored));
                    row
                })
                .collect::<Vec<_>>();
            Ok(json!({"held": rows}))
        }
        "message" => {
            let id = body["message"].as_str().unwrap_or_default();
            let Some(stored) = store.messages.get(id) else {
                return Err(Refusal::new("UNKNOWN_MESSAGE", format!("there is no message '{id}'"), "list messages with 'crane inbox NODE --all'"));
            };
            let mut row = view(stored);
            row["held"] = json!(stored.delivery.held);
            row["edge"] = json!(stored.delivery.edge);
            row["history"] = json!(stored.delivery.history);
            row["next"] = json!(next_actions(stored));
            row["decisions"] = json!(store.decisions.iter().filter(|decision| decision.message.as_deref() == Some(id)).collect::<Vec<_>>());
            Ok(row)
        }
        "edges" => {
            let rows = topology
                .edges
                .iter()
                .map(|edge| {
                    let on_edge = |state: DeliveryState| store.messages.values().filter(|stored| stored.delivery.edge.as_deref() == Some(edge.id.as_str()) && stored.delivery.state == state).count();
                    let hold = store.edges.get(&edge.id).cloned().unwrap_or_default();
                    json!({
                        "id": edge.id, "from": edge.from, "to": edge.to, "kinds": edge.kinds, "intent": edge.intent,
                        "delivery": edge.delivery, "held": hold.held, "hold_reason": hold.reason, "bound": edge.bound,
                        "carried": store.messages.values().filter(|stored| stored.delivery.edge.as_deref() == Some(edge.id.as_str())).count(),
                        "waiting": on_edge(DeliveryState::Held), "queued": on_edge(DeliveryState::Queued) + on_edge(DeliveryState::WaitingForAgent),
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({"edges": rows}))
        }
        other => Err(Refusal::new(
            "UNKNOWN_OPERATION",
            format!("'{other}' is not an operator view"),
            "use agents, inbox_of, runs, run, dead_letters, decisions, capabilities, held, message, or edges",
        )),
    }
}

/** Record a tool decision the hooks made for a node (best effort; the hook's own decision stands
 * whether or not this is recorded)
 * Input
    - workspace: &Workspace - repository
    - node: &str - node
    - operation: &str - tool.read, tool.write, or tool.execute
    - decision: Decision - the decision
    - reasons: Vec<String> - codes
    - explanation: String - explanation
    - now: u64 - Unix milliseconds
 * Output
    - None
*/
pub(crate) fn record_tool_decision(
    workspace: &Workspace,
    node: &str,
    operation: &str,
    decision: Decision,
    reasons: Vec<String>,
    explanation: String,
    now: u64,
) {
    let Ok(state) = State::load(workspace) else {
        return;
    };
    let Ok(Some(active)) = super::topology::active(&state) else {
        return;
    };
    let Ok(dir) = directory(workspace) else {
        return;
    };
    let _ = with_store(&dir, |store| {
        let run = store
            .ordered()
            .into_iter()
            .rev()
            .find(|stored| {
                stored
                    .delivery
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.holder == node)
            })
            .map(|stored| stored.message.correlation_id.clone())
            .or_else(|| {
                store
                    .ordered()
                    .into_iter()
                    .rev()
                    .find(|stored| stored.message.to == node)
                    .map(|stored| stored.message.correlation_id.clone())
            });
        let mut record_ = record(
            node,
            operation,
            decision,
            reasons,
            explanation,
            &active.policy_version,
            now,
        );
        record_.run = run;
        store.decide(record_);
        Ok(Value::Null)
    });
}
