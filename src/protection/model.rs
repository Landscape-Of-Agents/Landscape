// The one versioned domain contract of session protection, shared by the CLI, the hooks, the
// isolated worker, the CI verifier, the editor, and DataSea: protection modes, the signed policy,
// session leases, typed operations, and the subject every record is bound to. Authorization
// (ALLOW, REQUIRE_APPROVAL, DENY, QUARANTINE, ERROR), execution (SUCCESS, FAILURE, PARTIAL,
// UNKNOWN; none for an action that was never attempted) and assessment (COMPLIANT, VIOLATION,
// SUSPICIOUS, UNRESOLVED) stay separate, using the telemetry vocabulary Crane already has.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/** Schema of every protection record (leases, operations, evidence, status, verdicts) */
pub(crate) const SCHEMA: &str = "crane.protection/v1";

/** How strongly a session is protected
 * Variants
    - Observe - decisions are recorded as "would deny"; Crane's existing mandatory restrictions
      (protected files, integrity, signed selections) still apply
    - Enforce - covered adapters are blocked before the operation runs
    - Isolated - Enforce, and the agent runs confined in a disposable checkout; nothing reaches
      the trusted checkout except a verified promotion
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Observe,
    Enforce,
    Isolated,
}

impl Mode {
    /** Parse a mode name
     * Input
        - text: &str - observe, enforce, or isolated
     * Output
        - Result<Mode, String> - Error "MODE_UNKNOWN: ..." for any other name
    */
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        match text {
            "observe" => Ok(Self::Observe),
            "enforce" => Ok(Self::Enforce),
            "isolated" => Ok(Self::Isolated),
            other => Err(format!(
                "MODE_UNKNOWN: '{other}' is not a protection mode; use observe, enforce, or isolated"
            )),
        }
    }

    /** The mode's name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Enforce => "enforce",
            Self::Isolated => "isolated",
        }
    }
}

/** What a session may do with a command it cannot soundly evaluate (a compound or opaque shell
 * line, a script, an interpreter)
 * Variants
    - Deny - refuse it outside an isolated worker
    - Isolate - run it only inside an isolated worker (refused in the trusted checkout)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Opaque {
    Deny,
    Isolate,
}

/** What a session may do with a simple command or an unknown tool
 * Variants
    - Allow - decide it like any other operation
    - Approval - an owner approves the exact operation first
    - Deny - refuse it
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Gate {
    Allow,
    Approval,
    Deny,
}

/** Resource ceilings of an isolated worker
 * Fields
    - cpu_seconds: u64 - CPU time of the worker and its descendants (RLIMIT_CPU)
    - memory_mb: u64 - address space of each process (RLIMIT_AS)
    - wall_seconds: u64 - wall-clock time before the worker is stopped
    - processes: u64 - processes of the worker's user (RLIMIT_NPROC)
    - files: u64 - open files per process (RLIMIT_NOFILE)
    - network: bool - the worker keeps the host network (false: only loopback)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Limits {
    pub(crate) cpu_seconds: u64,
    pub(crate) memory_mb: u64,
    pub(crate) wall_seconds: u64,
    pub(crate) processes: u64,
    pub(crate) files: u64,
    #[serde(default)]
    pub(crate) network: bool,
}

impl Default for Limits {
    /** The default worker ceilings: 10 CPU minutes, 4 GiB, 30 minutes, 512 processes, 1024 files,
     * no network
     * Input
        - None
     * Output
        - Limits
    */
    fn default() -> Self {
        Self {
            cpu_seconds: 600,
            memory_mb: 4096,
            wall_seconds: 1800,
            processes: 512,
            files: 1024,
            network: false,
        }
    }
}

/** The signed session protection policy (one version of .crane/protection.json)
 * Fields
    - minimum_mode: Mode - no session may run weaker than this
    - max_minutes: u64 - longest lease
    - max_operations: u64 - largest operation budget of a lease
    - agents: Vec<String> - agents that may be admitted (claude, codex, copilot, gemini, generic)
    - effects: Vec<String> - effect classes a lease may allow (read, write, execute, other)
    - write_scopes: Vec<String> - globs a lease may write (the ceiling every task scope intersects)
    - network: Vec<String> - destinations (host names) a session may reach; empty: none
    - execute: Gate - simple shell commands
    - opaque: Opaque - commands that cannot be soundly evaluated
    - unknown_tools: Gate - tools whose effect is unknown
    - evidence: String - "mandatory" (no protected action without durable evidence) or "best_effort"
    - approval_minutes: u64 - how long an operation approval stays usable
    - unavailable_checks: String - "deny" (a check that cannot run denies) or "observe"
    - verifier_paths: Vec<String> - paths whose change in a candidate is a policy or verifier change
    - isolation: Limits - worker ceilings
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Policy {
    pub(crate) minimum_mode: Mode,
    pub(crate) max_minutes: u64,
    pub(crate) max_operations: u64,
    pub(crate) agents: Vec<String>,
    pub(crate) effects: Vec<String>,
    pub(crate) write_scopes: Vec<String>,
    #[serde(default)]
    pub(crate) network: Vec<String>,
    pub(crate) execute: Gate,
    pub(crate) opaque: Opaque,
    pub(crate) unknown_tools: Gate,
    pub(crate) evidence: String,
    pub(crate) approval_minutes: u64,
    pub(crate) unavailable_checks: String,
    pub(crate) verifier_paths: Vec<String>,
    #[serde(default)]
    pub(crate) isolation: Limits,
}

impl Default for Policy {
    /** The starting draft: enforce at least, 4 hours, 500 operations, every agent, read and write,
     * the whole repository, no network, commands need approval, opaque commands only in isolation,
     * unknown tools denied, mandatory evidence
     * Input
        - None
     * Output
        - Policy
    */
    fn default() -> Self {
        Self {
            minimum_mode: Mode::Enforce,
            max_minutes: 240,
            max_operations: 500,
            agents: ["claude", "codex", "copilot", "gemini", "generic"]
                .map(String::from)
                .to_vec(),
            effects: ["read", "write", "execute"].map(String::from).to_vec(),
            write_scopes: vec!["**".into()],
            network: Vec::new(),
            execute: Gate::Approval,
            opaque: Opaque::Isolate,
            unknown_tools: Gate::Deny,
            evidence: "mandatory".into(),
            approval_minutes: 15,
            unavailable_checks: "deny".into(),
            verifier_paths: [
                ".crane/**",
                ".github/workflows/**",
                ".github/hooks/**",
                ".claude/**",
                ".codex/**",
                ".gemini/**",
            ]
            .map(String::from)
            .to_vec(),
            isolation: Limits::default(),
        }
    }
}

impl Policy {
    /** Check a policy for values that cannot be enforced
     * Input
        - None (uses self)
     * Output
        - Vec<String> - "CODE: message" problems, empty when valid
    */
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.max_minutes == 0 || self.max_minutes > 24 * 60 {
            problems.push("MAX_MINUTES_INVALID: max_minutes must be between 1 and 1440".into());
        }
        if self.max_operations == 0 {
            problems.push("MAX_OPERATIONS_INVALID: max_operations must be at least 1".into());
        }
        for agent in &self.agents {
            if !AGENTS.contains(&agent.as_str()) {
                problems.push(format!(
                    "AGENT_UNKNOWN: '{agent}' is not an agent adapter ({})",
                    AGENTS.join(", ")
                ));
            }
        }
        for effect in &self.effects {
            if !EFFECTS.contains(&effect.as_str()) {
                problems.push(format!(
                    "EFFECT_UNKNOWN: '{effect}' is not an effect class ({})",
                    EFFECTS.join(", ")
                ));
            }
        }
        if self.write_scopes.is_empty() {
            problems.push(
                "WRITE_SCOPES_EMPTY: name at least one write scope (\"**\" for the repository)"
                    .into(),
            );
        }
        if !matches!(self.evidence.as_str(), "mandatory" | "best_effort") {
            problems.push("EVIDENCE_INVALID: evidence is mandatory or best_effort".into());
        }
        if !matches!(self.unavailable_checks.as_str(), "deny" | "observe") {
            problems
                .push("UNAVAILABLE_CHECKS_INVALID: unavailable_checks is deny or observe".into());
        }
        if self.approval_minutes == 0 || self.approval_minutes > 24 * 60 {
            problems.push(
                "APPROVAL_MINUTES_INVALID: approval_minutes must be between 1 and 1440".into(),
            );
        }
        if self.isolation.wall_seconds == 0 || self.isolation.cpu_seconds == 0 {
            problems.push(
                "ISOLATION_LIMITS_INVALID: worker time limits must be at least 1 second".into(),
            );
        }
        if self.isolation.network && self.network.is_empty() {
            problems.push("ISOLATION_NETWORK_UNLISTED: a worker with network needs the destinations it may reach in network".into());
        }
        problems
    }
}

/** Agent adapters a policy may admit */
pub(crate) const AGENTS: &[&str] = &["claude", "codex", "copilot", "gemini", "generic"];

/** Effect classes of a typed operation */
pub(crate) const EFFECTS: &[&str] = &["read", "write", "execute", "other"];

/** The state of a session lease
 * Variants
    - Active - operations are decided under it
    - Paused - nothing but reads until it is resumed; a paused worker cannot promote
    - Revoked - stopped by a person; its generation is invalid
    - Expired - its time ran out
    - Replaced - a newer lease for the same agent and worktree took over
    - Closed - ended normally, with its final assessment
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LeaseState {
    Active,
    Paused,
    Revoked,
    Expired,
    Replaced,
    Closed,
}

impl LeaseState {
    /** The state's name
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
            Self::Replaced => "replaced",
            Self::Closed => "closed",
        }
    }

    /** Whether the lease has ended for good
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn ended(self) -> bool {
        matches!(
            self,
            Self::Revoked | Self::Expired | Self::Replaced | Self::Closed
        )
    }
}

/** The starting state of the worktree when a lease was admitted
 * Fields
    - head: String - the commit checked out
    - dirty: std::collections::BTreeMap<String, String> - files that already differed from it (the
      person's own edits), each with its content digest ("missing" when deleted)
    - digest: String - digest of head and dirty together
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Baseline {
    pub(crate) head: String,
    pub(crate) dirty: std::collections::BTreeMap<String, String>,
    pub(crate) digest: String,
}

/** A session lease: who may do what, where, until when, under which signed policy
 * Fields
    - schema: String - SCHEMA
    - id: String - ses_... (the correlation ID of every record of the session)
    - generation: u64 - this machine's lease generation when it was admitted (monotonic; a
      revoked or replaced generation never becomes valid again)
    - state: LeaseState - current state
    - state_reason: Option<String> - why it left Active
    - actor: String - the person who admitted it
    - agent: String - registered agent adapter
    - provider_instance: Option<String> - the provider session bound at its first hook
    - repository_id: String - repository
    - worktree: String - canonical path of the trusted worktree
    - baseline: Baseline - starting state
    - task: String - task ID
    - policy_version: String - signed policy version it was admitted under
    - policy_digest: String - the governance manifest head at admission
    - mode: Mode - protection mode
    - created_at: u64 - Unix seconds
    - expires_at: u64 - Unix seconds
    - operations_max: u64 - operation budget
    - operations_used: u64 - operations decided so far (reads are free)
    - effects: Vec<String> - allowed effect classes
    - write_scopes: Vec<String> - task scope (already intersected with the policy)
    - network: Vec<String> - allowed destinations (already intersected)
    - approvals: Vec<String> - effects that need an owner's approval per operation
    - admission: Value - snapshot of what admission checked (integrity, signer, policy, ceilings)
    - coverage_lost: Vec<String> - reasons the session was not fully observed
    - reconcile: Vec<String> - operations whose outcome is uncertain until reconciled
    - closed_at: Option<u64> - Unix seconds
    - assessment: Option<String> - final assessment at close
    - signature: String - this machine's signature over the lease
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lease {
    pub(crate) schema: String,
    pub(crate) id: String,
    pub(crate) generation: u64,
    pub(crate) state: LeaseState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state_reason: Option<String>,
    pub(crate) actor: String,
    pub(crate) agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) provider_instance: Option<String>,
    pub(crate) repository_id: String,
    pub(crate) worktree: String,
    pub(crate) baseline: Baseline,
    pub(crate) task: String,
    pub(crate) policy_version: String,
    pub(crate) policy_digest: String,
    pub(crate) mode: Mode,
    pub(crate) created_at: u64,
    pub(crate) expires_at: u64,
    pub(crate) operations_max: u64,
    pub(crate) operations_used: u64,
    pub(crate) effects: Vec<String>,
    pub(crate) write_scopes: Vec<String>,
    pub(crate) network: Vec<String>,
    pub(crate) approvals: Vec<String>,
    pub(crate) admission: Value,
    #[serde(default)]
    pub(crate) coverage_lost: Vec<String>,
    #[serde(default)]
    pub(crate) reconcile: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) closed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) assessment: Option<String>,
    #[serde(default)]
    pub(crate) signature: String,
}

/** One resource a typed operation names
 * Fields
    - path: String - repository-relative canonical path (or the destination for network)
    - kind: String - file, directory, network, or command
    - before: Option<String> - content digest before the operation ("missing" when absent)
*/
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Resource {
    pub(crate) path: String,
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before: Option<String>,
}

/** A tool request normalized from any adapter
 * Fields
    - id: String - op_... (stable for the same session, inputs, and pre-state)
    - session: String - lease ID ("" when no lease applies)
    - generation: u64 - the lease generation it was decided under
    - agent: String - adapter
    - tool: String - provider tool name
    - effect: String - read, write, execute, or other
    - resources: Vec<Resource> - what it names
    - inputs_digest: String - digest of the raw tool input (never the input itself)
    - prestate_digest: String - digest of the named resources' state before it
    - opaque: bool - a command that cannot be soundly evaluated
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Operation {
    pub(crate) id: String,
    pub(crate) session: String,
    pub(crate) generation: u64,
    pub(crate) agent: String,
    pub(crate) tool: String,
    pub(crate) effect: String,
    pub(crate) resources: Vec<Resource>,
    pub(crate) inputs_digest: String,
    pub(crate) prestate_digest: String,
    pub(crate) opaque: bool,
}

/** What the protection layer adds to a pre-tool decision (it only tightens)
 * Fields
    - decision: crate::telemetry::model::Decision - its decision for the operation
    - rule: &'static str - reason code
    - reason: String - one line for the agent and the person
    - next: String - what can be done next
    - owner_approval: bool - the operation waits for an owner's approval through Crane (never
      through the agent's own prompt)
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Restriction {
    pub(crate) decision: crate::telemetry::model::Decision,
    pub(crate) rule: &'static str,
    pub(crate) reason: String,
    pub(crate) next: String,
    pub(crate) owner_approval: bool,
}

/** Intersect two glob lists: a path is in the result when both lists cover it. Kept as the more
 * specific glob of each pair where one covers the other (everything intersected with the src tree is the src tree)
 * Input
    - left: &[String] - globs
    - right: &[String] - globs
 * Output
    - Vec<String> - sorted, deduplicated
*/
pub(crate) fn intersect_globs(left: &[String], right: &[String]) -> Vec<String> {
    let mut result = BTreeSet::new();
    for a in left {
        for b in right {
            if a == b || covers(b, a) {
                result.insert(a.clone());
            } else if covers(a, b) {
                result.insert(b.clone());
            }
        }
    }
    result.into_iter().collect()
}

/** Whether a glob covers every path another glob names (conservative: "**", equal globs, and
 * a directory glob over anything under that directory)
 * Input
    - outer: &str - wider glob
    - inner: &str - narrower glob
 * Output
    - bool
*/
pub(crate) fn covers(outer: &str, inner: &str) -> bool {
    if outer == "**" || outer == inner {
        return true;
    }
    if let Some(prefix) = outer.strip_suffix("/**") {
        return inner == prefix || inner.starts_with(&format!("{prefix}/"));
    }
    !inner.contains('*') && crate::platform::glob::matches(outer, inner)
}

/** Whether a repository path is inside any of the globs
 * Input
    - globs: &[String] - write scopes
    - path: &str - repository-relative path
 * Output
    - bool
*/
pub(crate) fn in_scope(globs: &[String], path: &str) -> bool {
    globs
        .iter()
        .any(|glob| glob == "**" || crate::platform::glob::matches(glob, path))
}
